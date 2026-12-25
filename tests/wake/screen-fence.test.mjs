// The fence, wake/tools/screen-fence.mjs: the judging of a built helper program, read two ways
// (objdump's import listing and a plain search of the file's bytes), and the scan of the helper's
// source as text. Made-up listings, byte blocks and source trees, and the real wake/screen read as
// text: nothing here builds or runs a program.
// Run alone: node --test tests/wake/screen-fence.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  NEVER_FUNCTIONS, NEVER_ADDED, NEVER_TEXTS, NEVER_DLLS, NEVER_DLL_STEMS, NEVER_CLSIDS, LONGER_NAMES, REAL_ONLY, OWN_WINDOW_ONLY,
  DEV_TEXTS, DEV_TEXTS_BUILT, TEST_COMMAND_TEXTS, DEV_COMMAND_TEXTS, KNOWN_IMPORT, MIN_DLLS, ROLES, WINDOWS_PARTS, LIBRARIES, DESKTOP_ACTS, TIME_ACTS, TARGET_FILE,
  TARGET_READS, INPUT_ACTS, SHUTDOWN_ACTS, INJECT_PARTS, PROOF_ONLY, SYSTEM_NEVER, PROOF_NO_WINDOW, PROOF_NO_OTHER, PROOF_DLLS,
  PROOF_OLEAUT32, PROOF_WINDOWS_PARTS, PROOF_DIR, PROOF_WIN_FILE, PROOF_READS, PROOF_TOP, PROOF_NAMES, PROOF_NEVER, TOKEN_RIGHTS_NEVER,
  STARTER_FILE, PIPE_FILE, PIPE_NEVER, INSTALLED_ONLY, INSTALLED_ONLY_NAMES, INSTALLED_SHARED, INSTALLED_MUST, INSTALLED_NO_LOCK, NTDLL_NAMES, ACCESS_READS, ACCESS_WORDS, TOKEN_FILE,
  REAL_STARTER_FILE, WAKE_FILE, WAKE_EVENT, OPEN_FOLDER_FILES, STARTS, STD_START_NAMES, REGISTRY_CALLS, RES_FILE, TOKEN_READS,
  HOTKEY_FILE, HOTKEY_NO_WINDOW, versionWords, packageVersion, judgeProgram, readListing, readCrate, scanCrate, rustStrings, rustCode,
  INSTALLED_EXTRA, INSTALLED_EXTRA_NAMES, INSTALLED_UNCLEAR, BOTH_SEPARATOR, judgeBoth,
  DESK_FILE, DESK_READS, DESK_ACCESS_READS, DESK_ACCESS_WORDS, DESK_PINS, DEV_WIRE_TEXTS,
  STAGE3_DEV_TEXTS, AWAY_FILES, AWAY_GATE, AWAY_DEV_FILES, AWAY_STAND_INS, AWAY_DEV_ONLY, FORWARD_FILE, FORWARD_PINS, GATE_FILE, GATE_FORBID, GATE_WORDS,
  INSTALLED_AWAY_TEXTS, INSTALLED_AWAY_TEXTS_BUILT, INSTALLED_UNLOCK_TEXTS, AWAY_TEXT_PINS, SITE_FILE, SITE_SOURCE,
  SITE_NAME, SITE_STAND_IN, SITE_EXAMPLE, SITE_ASK_PATH, SITE_PINS, siteAddressHost, INJECT_FILES, POWER_FILE,
} from '../../wake/tools/screen-fence.mjs';

const FENCE = fileURLToPath(new URL('../../wake/tools/screen-fence.mjs', import.meta.url));
const CRATE = fileURLToPath(new URL('../../wake/screen/', import.meta.url));
const CARGO_TOML = fileURLToPath(new URL('../../wake/screen/Cargo.toml', import.meta.url));
const CARGO_LOCK = fileURLToPath(new URL('../../wake/screen/Cargo.lock', import.meta.url));
const NEVER_NAMES = [...NEVER_FUNCTIONS, ...NEVER_ADDED];
/** The helper's kinds of program; the layout probe has tests of its own below. */
const KINDS = ['dev', 'installed', 'test'];
/**
 * Stage 3's build step 1: its new development texts (plan, "The fence: new names by list"). Each
 * joins DEV_TEXTS_BUILT with the part that adds it to the source.
 */
const STAGE3_STEP1_TEXTS = ['away off', 'phone far', 'phone near', 'knock bad', 'form old', 'form new', 'dev-outside'];
/**
 * Step 1's `code ok`, which build step 2's Part E took out of the code, the lists and the fence:
 * the real code stands where it stood in.
 */
const GONE_STEP1_TEXT = 'code ok';
/**
 * Stage 3's build step 2: its new development texts (its plan, "The fence: new names by list"):
 * five stand-ins for the owner, three of the development build's own, and the development away
 * code's text. Each joins DEV_TEXTS_BUILT with the part that adds it to the source.
 */
const STAGE3_STEP2_TEXTS = [
  'away ask', 'ask day', 'ask week', 'ask open', 'ask done', 'away end', 'pass late', 'still soon', 'development away code',
];
/**
 * The unlock plan's part H6: two stand-ins for the owner's clicks on Lock the PC after away control,
 * and the development build's own three for the key that opens the pretend PIN box.
 */
const UNLOCK_DEV_TEXTS = ['endlock ask', 'endlock on', 'lock opens ctrl', 'lock opens space', 'lock opens none'];
/** The Timer: the stand-in for the owner's click on "Clear the timer". */
const TIMER_DEV_TEXT = 'timer clear';

// ---- Made-up programs --------------------------------------------------------------------

/** Twelve DLLs, as a helper imports them. kernel32 is named twice, in two cases, as real listings do. */
const BASE = {
  'KERNEL32.dll': ['CreateMutexW', 'CreateThread'],
  'USER32.dll': ['PostMessageW', 'GetMessageW', 'GetClipCursor'],
  'ADVAPI32.dll': ['GetTokenInformation'],
  'ole32.dll': ['CoInitializeEx'],
  'oleaut32.dll': ['SysFreeString'],
  'bcrypt.dll': ['BCryptGenRandom'],
  'd3d11.dll': ['D3D11CreateDevice'],
  'dxgi.dll': ['CreateDXGIFactory1'],
  'ws2_32.dll': ['WSAStartup'],
  'winhttp.dll': ['WinHttpOpen'],
  'shell32.dll': ['Shell_NotifyIconW'],
  'ntdll.dll': ['RtlNtStatusToDosError'],
  'kernel32.dll': ['GetCurrentProcessId'],
};

/** The imports with more names added under one DLL. */
const plus = (imports, dll, ...names) => ({ ...imports, [dll]: [...(imports[dll] ?? []), ...names] });
/** The imports with these names taken out, wherever they are. */
const minus = (imports, ...names) =>
  Object.fromEntries(Object.entries(imports).map(([dll, list]) => [dll, list.filter((n) => !names.includes(n))]));
/** The first `count` DLLs of BASE only. */
const firstDlls = (count) => Object.fromEntries(Object.entries(BASE).slice(0, count));

const hex8 = (n) => n.toString(16).padStart(8, '0');

/** An `objdump -p` listing in the form MinGW's objdump prints for a PE program. */
function listingOf(imports, { delay = 0, extra = [], header = true } = {}) {
  const lines = [
    'prog.exe:     file format pei-x86-64',
    '',
    'Characteristics 0x226',
    '\texecutable',
    '',
    'The Data Directory',
    'Entry 0 0000000000000000 00000000 Export Directory [.edata (or where ever we found it)]',
    'Entry 1 0000000000559000 00003208 Import Directory [parts of .idata]',
    'Entry b 0000000000000000 00000000 Bound Import Directory',
    'Entry c 0000000000559c88 00000a18 Import Address Table Directory',
    `Entry d ${delay ? '00000000005a0000' : '0000000000000000'} ${hex8(delay)} Delay Import Directory`,
    'Entry e 0000000000000000 00000000 CLR Runtime Header',
    '',
    'There is an import table in .idata at 0x40559000',
    '',
  ];
  if (header) {
    lines.push(
      'The Import Tables (interpreted .idata section contents)',
      ' vma:            Hint    Time      Forward  DLL       First',
      '                 Table   Stamp     Chain    Name      Thunk',
    );
    let vma = 0x559c88;
    let row = 0x559000;
    for (const [dll, names] of Object.entries(imports)) {
      lines.push(` ${hex8(row)}\t00559270 00000000 00000000 0055bb8c ${hex8(vma)}`, '', `\tDLL Name: ${dll}`,
        '\tvma:     Ordinal  Hint  Member-Name  Bound-To');
      names.forEach((name, hint) => {
        lines.push(`\t${hex8(vma)}  <none>  ${hint.toString(16).padStart(4, '0')}  ${name}`);
        vma += 8;
      });
      lines.push('');
      row += 0x14;
    }
    lines.push(...extra, ` ${hex8(row)}\t00000000 00000000 00000000 00000000 00000000`, '');
  }
  lines.push(
    'The Function Table (interpreted .pdata section contents)',
    'vma:\t\t\tBeginAddress\t EndAddress\t  UnwindData',
    ' 00000001404fa000:\t0000000140001000 0000000140001001 0000000140515000',
    '',
    'PE File Base Relocations (interpreted .reloc section contents)',
  );
  return lines.join('\n');
}

/**
 * A program's bytes: "MZ", then each import's hint and name (NUL-ended) and each DLL's name, as a
 * linker writes them, then `texts` as UTF-8 and `wide` as UTF-16, each between NULs, then `raw`
 * byte blocks as they are.
 */
function bytesOf(imports, { texts = [], wide = [], raw = [] } = {}) {
  const parts = [Buffer.from('MZ\x90\0', 'latin1'), Buffer.alloc(60)];
  for (const [dll, names] of Object.entries(imports)) {
    names.forEach((name, hint) => parts.push(Buffer.from([hint & 0xff, hint >> 8]), Buffer.from(`${name}\0\0`, 'latin1')));
    parts.push(Buffer.from(`${dll}\0`, 'latin1'));
  }
  for (const text of texts) parts.push(Buffer.from(`\0${text}\0`, 'utf8'));
  for (const text of wide) parts.push(Buffer.from(`\0${text}\0`, 'utf16le'));
  parts.push(...raw);
  return Buffer.concat(parts);
}

/** The made-up site every made-up installed program asks, at a name no one can hold. */
const PROGRAM_SITE = 'app.example.test';

/**
 * A whole made-up program of one kind: what each kind holds today when all is well. An installed
 * program makes no mutex (finding 4), so its CreateMutexW goes, and it holds every name it must.
 * It is judged with the site's host (`site`, PROGRAM_SITE unless a test hands in another or null)
 * and holds the one address it asks there, as the open source plan's step 2 left it.
 */
function program(role, { imports = BASE, texts, wide = [], raw = [], bare = false, site = PROGRAM_SITE, ...listing } = {}) {
  const held = texts ?? devTextsOf(role);
  const all = role === 'installed' && !bare ? withInstalled(minus(imports, ...INSTALLED_NO_LOCK)) : imports;
  const asked = role === 'installed' && site ? [`https://${site}${SITE_ASK_PATH}`] : [];
  const made = { role, listing: listingOf(all, listing), bytes: bytesOf(all, { texts: [...held, ...asked], wide, raw }) };
  return role === 'installed' && site ? { ...made, site } : made;
}

/** The DLL a name the installed program must hold comes from. */
function mustDll(name) {
  return (INSTALLED_ONLY[name] ?? INSTALLED_SHARED[name]).dll;
}

/**
 * The imports with every name the installed program must hold (Part J) added from its own DLL,
 * but those already there, so a made-up installed program is whole unless a test asks for it bare.
 */
function withInstalled(imports) {
  const held = new Set(Object.values(imports).flat());
  return INSTALLED_MUST.filter((name) => !held.has(name)).reduce((all, name) => plus(all, mustDll(name), name), imports);
}

/**
 * The texts the fence wants in a program of this kind today, so a test can add to them: the
 * development texts built so far, and in the installed program the away path's words built so far
 * (stage 3, build step 2) and the unlock's (its plan's part H6).
 */
function devTextsOf(role) {
  if (role === 'dev') return DEV_TEXTS_BUILT;
  return role === 'installed' ? [...INSTALLED_AWAY_TEXTS_BUILT, ...INSTALLED_UNLOCK_TEXTS] : [];
}

const passes = (result) => {
  assert.deepEqual(result.reasons, [], 'no reasons');
  assert.equal(result.pass, true);
};
const fails = (result, pattern) => {
  assert.equal(result.pass, false, `fails (${pattern})`);
  assert.ok(result.reasons.some((reason) => pattern.test(reason)), `a reason matches ${pattern}: ${result.reasons.join(' | ')}`);
};
const esc = (text) => text.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');

// ---- The lists -----------------------------------------------------------------------------

test('the lists hold the design names and nothing twice', () => {
  assert.equal(NEVER_FUNCTIONS.length, 20);
  for (const name of ['keybd_event', 'mouse_event', 'SetCursorPos', 'SetWindowsHookExW', 'ClipCursor', 'SendMessageW', 'SendDlgItemMessageW']) {
    assert.ok(NEVER_FUNCTIONS.includes(name), name);
  }
  assert.deepEqual(NEVER_TEXTS, ['InputInjector', 'WScript.Shell', 'SendWait', 'powershell']);
  assert.deepEqual(NEVER_DLLS, ['win32u.dll', 'UIAutomationCore.dll', 'oleacc.dll']);
  assert.deepEqual(NEVER_DLL_STEMS, ['win32u', 'uiautomationcore', 'oleacc']);
  assert.deepEqual(LONGER_NAMES, {
    ClipCursor: ['GetClipCursor'], OpenProcess: ['OpenProcessToken'], CreateProcessA: ['CreateProcessAsUserW'],
    SetEvent: ['SetEventOnCompletion', 'EnqueueSetEvent', 'SetEventHandle'],
    'lock on': ['endlock on'],
  });
  assert.deepEqual(Object.keys(NEVER_CLSIDS), ['CUIAutomation', 'CUIAutomation8']);
  // Found in user32's own exports at the review: more injection calls, a hook call, IME messages.
  for (const name of ['InjectPointerInput', 'InjectDeviceInput', 'InjectGenericHidInput', 'InjectTouchpadAction',
    'InitializePointerDeviceInjection', 'InitializePointerDeviceInjectionEx', 'InitializeGenericHidInjection',
    'InitializeInputDeviceInjection', 'SetWindowsHookExAW', 'RegisterUserApiHook', 'SendIMEMessageExA', 'SendIMEMessageExW']) {
    assert.ok(NEVER_ADDED.includes(name), name);
  }
  assert.deepEqual(REAL_ONLY, ['SendInput', 'LockWorkStation', 'RegisterHotKey', 'SetSuspendState']);
  assert.deepEqual(OWN_WINDOW_ONLY, ['PostMessageW']);
  // The design's seventeen, `bond no`, the stand-in for Doesn't match, which build step 4 adds, the
  // face's three of full access, build step 1, Part D, the ask's two pretend clicks of Part E, and
  // Part F's four pretend changes of the desktop, step 2's Part B's three of a face misbehaving, and
  // Part C's two for the core's own read of the lock, and Part D's nine test commands of the
  // development build's own, and step 3's Part B's three of a move to another desktop that Windows
  // refuses, or lets through again, and Part C's three of the stop keys on the secure desktop, and
  // Part G's one of a close asked of the face's window. Last, from step 3's security review (note
  // 26), that close's word on the pipe. Then stage 3's build step 1, Part A: three test commands,
  // five of the development build's own and the outside address's stand-in, nine in all. Then stage
  // 3's build step 2, Part A: five test commands, three of the development build's own and the
  // development away code's text, nine more. Then Part C took `away on` out, with the code: one
  // less. Part E took `code ok` out with the code: one less again. Then the unlock plan's part H6:
  // two test commands and three of the development build's own. Last, the Timer's one test command.
  assert.equal(DEV_TEXTS.length, 71);
  assert.deepEqual(DEV_WIRE_TEXTS, ['dev_close']);
  assert.deepEqual(DEV_COMMAND_TEXTS, [
    'lock on', 'lock off', 'secure on', 'secure off', 'reach normal', 'reach full', 'pause old', 'pause new', 'chaos off',
    'phone far', 'phone near', 'knock bad', 'form old', 'form new',
    'away end', 'pass late', 'still soon',
    'lock opens ctrl', 'lock opens space', 'lock opens none',
  ]);
  assert.ok(TEST_COMMAND_TEXTS.includes('away off'));
  // The real code took the place of `code ok` (Part E): it is in no list, and no stand-in either.
  for (const list of [TEST_COMMAND_TEXTS, DEV_COMMAND_TEXTS, DEV_TEXTS, DEV_TEXTS_BUILT]) assert.ok(!list.includes(GONE_STEP1_TEXT));
  for (const word of ['CodeOk', 'code_ok']) assert.ok(!AWAY_STAND_INS.includes(word), word);
  // Nothing ticks the switch but an ask's answer (rule 9): `away on` is no command, in no list.
  assert.ok(!DEV_TEXTS.includes('away on') && !DEV_TEXTS_BUILT.includes('away on'));
  for (const text of ['away ask', 'ask day', 'ask week', 'ask open', 'ask done']) assert.ok(TEST_COMMAND_TEXTS.includes(text), text);
  assert.deepEqual(STAGE3_DEV_TEXTS, ['dev-outside', 'development away code']);
  assert.equal(new Set(DEV_TEXTS).size, DEV_TEXTS.length, 'no development text twice');
  for (const text of DEV_COMMAND_TEXTS) assert.ok(!TEST_COMMAND_TEXTS.includes(text), text);
  assert.ok(TEST_COMMAND_TEXTS.includes('bond no'));
  for (const text of ['face gone', 'face sleep', 'wake now', 'ask yes', 'ask no', 'desktop prompt', 'desktop lock', 'desktop signin',
    'desktop normal', 'face freeze', 'face flood', 'face late', 'lock read on', 'lock read off', 'move fail input', 'move fail capture',
    'move ok', 'stopkey secure none', 'stopkey secure ok', 'stopkey heard', 'face close']) {
    assert.ok(TEST_COMMAND_TEXTS.includes(text), text);
  }
  for (const text of DEV_TEXTS_BUILT) assert.ok(DEV_TEXTS.includes(text), text);
  // All of them but stage 3's, which join DEV_TEXTS_BUILT part by part, each with the part that adds
  // it. Step 1's are all built; step 2's join from its Parts C to I: Part D's six are built.
  const waiting = [...STAGE3_STEP1_TEXTS, ...STAGE3_STEP2_TEXTS].filter((t) => !DEV_TEXTS_BUILT.includes(t));
  assert.deepEqual([...DEV_TEXTS_BUILT, ...waiting].sort(), [...DEV_TEXTS].sort());
  assert.deepEqual(DEV_TEXTS_BUILT, [
    'rws-dev', 'development key', '--dev', '(dev)', 'Pretend the PC is locked', 'Drop the link for', 'dev-ntfy', 'development bond',
    'allow on', 'allow off', 'control stop', 'hotkey taken', 'hotkey free', 'input is drawn here', 'front admin',
    'bond matches', 'bond reset', 'bond no', 'face gone', 'face sleep', 'wake now', 'ask yes', 'ask no',
    'desktop prompt', 'desktop lock', 'desktop signin', 'desktop normal', 'face freeze', 'face flood', 'face late',
    'lock read on', 'lock read off', 'move fail input', 'move fail capture', 'move ok',
    'stopkey secure none', 'stopkey secure ok', 'stopkey heard', 'face close',
    'lock on', 'lock off', 'secure on', 'secure off', 'reach normal', 'reach full', 'pause old', 'pause new', 'chaos off',
    'dev_close', 'dev-outside', 'away off',
    'phone far', 'phone near', 'knock bad', 'form old', 'form new',
    'away ask', 'ask day', 'ask week', 'ask open', 'ask done', 'development away code',
    'away end', 'pass late', 'still soon',
    'endlock ask', 'endlock on', 'lock opens ctrl', 'lock opens space', 'lock opens none',
    'timer clear',
  ]);
  // Stage 3, build step 1, Part H: the last texts of the step are built; none waits now.
  assert.deepEqual(STAGE3_STEP1_TEXTS.filter((t) => !DEV_TEXTS_BUILT.includes(t)), []);
  // Build step 2, Part I: the lists are closed. Every development text is built, so the development
  // program must hold each of them, and the installed one none.
  assert.deepEqual(STAGE3_STEP2_TEXTS.filter((t) => !DEV_TEXTS_BUILT.includes(t)), []);
  assert.deepEqual([...DEV_TEXTS_BUILT].sort(), [...DEV_TEXTS].sort());
  // Part D's files: the only start and the only pipe, and what no file under src/ may name.
  assert.equal(STARTER_FILE, 'src/start.rs');
  assert.equal(PIPE_FILE, 'src/pipe.rs');
  for (const name of ['CreateNamedPipeW', 'CreateNamedPipeA', 'ConnectNamedPipe', 'CallNamedPipeW', 'WaitNamedPipeW', 'CreatePipe',
    'ImpersonateNamedPipeClient', 'ImpersonateLoggedOnUser', 'ImpersonateSelf']) {
    assert.ok(PIPE_NEVER.includes(name), name);
  }
  assert.equal(new Set(PIPE_NEVER).size, PIPE_NEVER.length, 'no pipe name twice');
  assert.deepEqual(ROLES, ['dev', 'installed', 'test', 'probe', 'proof']);
  // The installed program makes no mutex since step 2's security review, finding 4: its known
  // import is its first call as a service, as the proof's is.
  assert.equal(KNOWN_IMPORT.dev, 'CreateMutexW');
  assert.equal(KNOWN_IMPORT.test, 'CreateMutexW');
  assert.equal(KNOWN_IMPORT.installed, 'StartServiceCtrlDispatcherW');
  assert.ok(INSTALLED_MUST.includes(KNOWN_IMPORT.installed));
  assert.deepEqual(INSTALLED_NO_LOCK, ['CreateMutexW', 'CreateMutexA', 'CreateMutexExW', 'CreateMutexExA']);
  assert.equal(KNOWN_IMPORT.probe, 'SetUnhandledExceptionFilter');
  assert.equal(MIN_DLLS, 10);
  const all = [...NEVER_NAMES, ...REAL_ONLY, ...OWN_WINDOW_ONLY];
  assert.equal(new Set(all).size, all.length, 'no name is on two lists');
  for (const name of NEVER_ADDED) assert.ok(!NEVER_FUNCTIONS.includes(name), `${name} is added, not the design's`);
});

// ---- Programs that pass ---------------------------------------------------------------------

test('a development program with every name it should hold passes', () => {
  passes(judgeProgram(program('dev')));
});

test('an installed program without the development texts passes', () => {
  passes(judgeProgram(program('installed')));
});

test('a test program is judged on the first two lists only', () => {
  passes(judgeProgram(program('test', { imports: minus(BASE, 'PostMessageW') })));
  passes(judgeProgram(program('test', { texts: DEV_TEXTS })));
});

test('GetClipCursor is another call, imported or kept as text: it only reads', () => {
  // GetClipCursor is in BASE. The plain search finds ClipCursor inside it and passes over it.
  passes(judgeProgram(program('installed', { texts: [...devTextsOf('installed'), 'GetClipCursorPos', 'xGetClipCursor'], wide: ['GetClipCursor'] })));
});

test('a list name packed against other text fails: the byte search is plain', () => {
  // Rust keeps its texts with no NUL between them, so a name sits against its neighbours.
  for (const role of KINDS) {
    for (const text of ['MySendInputTable', 'xSetCursorPos', 'devSendInputEx', 'capture startedkeybd_event', 'SendInputUp00',
      '12SetCursorPos17h', 'ClipCursorGet', 'GetClipCursorClipCursor']) {
      fails(judgeProgram(program(role, { texts: [...devTextsOf(role), text] })), /as text/);
    }
    fails(judgeProgram(program(role, { wide: ['startedSetCursorPos'] })), /SetCursorPos as UTF-16 text/);
  }
});

// ---- The "never" list ----------------------------------------------------------------------

test('every never name, imported, fails every kind of program', () => {
  for (const role of KINDS) {
    for (const name of NEVER_NAMES) {
      fails(judgeProgram(program(role, { imports: plus(BASE, 'USER32.dll', name) })), new RegExp(`\\bimports ${name}\\b.*never`));
    }
  }
});

test('a never name kept as text fails, as ASCII and as UTF-16', () => {
  for (const role of KINDS) {
    for (const name of NEVER_NAMES) {
      const devTexts = role === 'dev' ? DEV_TEXTS_BUILT : [];
      fails(judgeProgram(program(role, { texts: [...devTexts, name] })), new RegExp(`\\b${name}\\b.*as text`));
      fails(judgeProgram(program(role, { wide: [name] })), new RegExp(`\\b${name}\\b.*as UTF-16 text`));
    }
  }
});

test('the text InputInjector fails, in any case and either encoding', () => {
  for (const role of KINDS) {
    const devTexts = role === 'dev' ? DEV_TEXTS_BUILT : [];
    for (const text of ['Windows.UI.Input.Preview.Injection.InputInjector', 'IInputInjectorStatics', 'inputinjector']) {
      fails(judgeProgram(program(role, { texts: [...devTexts, text] })), /InputInjector/);
      fails(judgeProgram(program(role, { wide: [text] })), /InputInjector.*UTF-16/);
    }
  }
});

test('the texts that start a key-sending script fail, in any case and either encoding', () => {
  for (const role of KINDS) {
    for (const [text, name] of [['(New-Object -ComObject WScript.Shell).SendKeys', 'WScript.Shell'], ['wscript.shell', 'WScript.Shell'],
      ['SendKeys.SendWait("x")', 'SendWait'], ['POWERSHELL.EXE', 'powershell'], ['C:\\Windows\\System32\\WindowsPowerShell', 'powershell']]) {
      fails(judgeProgram(program(role, { texts: [...devTextsOf(role), text] })), new RegExp(`text ${esc(name)}\\b`));
      fails(judgeProgram(program(role, { wide: [text] })), new RegExp(`text ${esc(name)}\\b.*UTF-16`));
    }
    // Today's programs hold dtls error names such as SendKeysNotAvailable: SendKeys alone is not a reason.
    passes(judgeProgram(program(role, { texts: [...devTextsOf(role), 'NumberExhaustedepochSendKeysNotAvailableRecvKeys'] })));
  }
});

test("UI Automation's class ids fail, as GUID bytes and as text", () => {
  /** A GUID's 16 bytes as Windows keeps them: the first three parts little-endian. */
  const guid = (text) => {
    const b = Buffer.from(text.replace(/-/g, ''), 'hex');
    return Buffer.concat([b.subarray(0, 4).reverse(), b.subarray(4, 6).reverse(), b.subarray(6, 8).reverse(), b.subarray(8)]);
  };
  for (const role of KINDS) {
    for (const [name, id] of Object.entries(NEVER_CLSIDS)) {
      fails(judgeProgram(program(role, { raw: [guid(id)] })), new RegExp(`class id of ${name}\\b`));
      fails(judgeProgram(program(role, { texts: [...devTextsOf(role), `{${id.toUpperCase()}}`] })), new RegExp(`class id of ${name}\\b.*text`));
      fails(judgeProgram(program(role, { wide: [id] })), new RegExp(`class id of ${name}\\b.*text`));
    }
  }
});

test('an import whose name marks an injection or hook call fails, on a list or not', () => {
  for (const role of KINDS) {
    for (const name of ['InjectFutureInput', 'InitializeFutureDeviceInjection', 'SetWindowsHookFuture']) {
      fails(judgeProgram(program(role, { imports: plus(BASE, 'USER32.dll', name) })), new RegExp(`imports ${name}\\b.*injection or hook`));
    }
    passes(judgeProgram(program(role, { imports: plus(BASE, 'KERNEL32.dll', 'InitializeCriticalSection') })));
  }
});

test('an import from a never DLL fails, whatever its case, with ".dll" or without', () => {
  for (const role of KINDS) {
    // link! can name a DLL as written, so an import may come from "win32u" with no ".dll".
    for (const dll of [...NEVER_DLLS, 'WIN32U.DLL', 'uiautomationcore.dll', 'OleAcc.dll', 'win32u', 'OLEACC', 'UIAutomationCore']) {
      fails(judgeProgram(program(role, { imports: plus(BASE, dll, 'SomeCall') })), new RegExp(`imports from ${esc(dll)}: a never DLL`, 'i'));
    }
  }
});

test('a never DLL named only as text fails, as ASCII and as UTF-16, with ".dll" or without', () => {
  for (const role of KINDS) {
    const devTexts = role === 'dev' ? DEV_TEXTS_BUILT : [];
    // LoadLibrary adds ".dll" itself, so the bare names count too.
    for (const dll of ['win32u.dll', 'C:\\Windows\\System32\\OLEACC.dll', 'UIAutomationCore.DLL', 'win32u', 'OLEACC', 'uiautomationcore']) {
      fails(judgeProgram(program(role, { texts: [...devTexts, dll] })), /never DLL/);
      fails(judgeProgram(program(role, { wide: [dll] })), /never DLL.*UTF-16/);
    }
  }
});

// ---- The "real only" list ------------------------------------------------------------------

test('a real only name fails every program built without the real sink', () => {
  for (const role of KINDS) {
    for (const name of REAL_ONLY) {
      fails(judgeProgram(program(role, { imports: plus(BASE, 'USER32.dll', name) })), new RegExp(`\\bimports ${name}\\b.*real sink`));
      const devTexts = role === 'dev' ? DEV_TEXTS_BUILT : [];
      fails(judgeProgram(program(role, { texts: [...devTexts, name] })), new RegExp(`\\b${name}\\b.*as text`));
      fails(judgeProgram(program(role, { wide: [name] })), new RegExp(`\\b${name}\\b.*UTF-16`));
    }
  }
});

test('an installed program built with the real sink holds every real only name, seen by both readers', () => {
  const real = plus(plus(BASE, 'USER32.dll', 'SendInput', 'RegisterHotKey', 'LockWorkStation'), 'POWRPROF.dll', 'SetSuspendState');
  passes(judgeProgram({ ...program('installed', { imports: real }), realSink: true }));
  // Built with the real sink, a program that imports none of them is wrong too.
  fails(judgeProgram({ ...program('installed'), realSink: true }), /does not import SendInput/);
  for (const name of REAL_ONLY) {
    fails(judgeProgram({ ...program('installed', { imports: minus(real, name) }), realSink: true }), new RegExp(`does not import ${name}\\b`));
    // objdump lists it but the bytes don't hold it: the readers disagree.
    const listed = program('installed', { imports: real });
    const bare = program('installed', { imports: minus(real, name) });
    fails(judgeProgram({ ...listed, bytes: bare.bytes, realSink: true }), new RegExp(`readers disagree.*\\b${name}\\b`));
    // The bytes hold it but objdump doesn't list it: the readers disagree.
    fails(judgeProgram({ ...listed, listing: bare.listing, realSink: true }), new RegExp(`\\b${name}\\b`));
  }
});

test('only the installed program can be judged as having the real sink', () => {
  for (const role of ['dev', 'test']) fails(judgeProgram({ ...program(role), realSink: true }), /only the installed program/);
});

// ---- The "own window only" list -----------------------------------------------------------

test('both helpers import PostMessageW, and both readers see it', () => {
  const without = minus(BASE, 'PostMessageW');
  for (const role of ['dev', 'installed']) {
    fails(judgeProgram(program(role, { imports: without })), /does not import PostMessageW/);
    // Only objdump lists it.
    fails(judgeProgram({ ...program(role), bytes: program(role, { imports: without }).bytes }), /readers disagree.*PostMessageW/);
    // Only the bytes hold it.
    fails(judgeProgram({ ...program(role), listing: listingOf(without) }), /PostMessageW/);
  }
});

// ---- The development texts ----------------------------------------------------------------

test('the development program holds every development text built so far, in either encoding', () => {
  for (const text of DEV_TEXTS_BUILT) {
    const others = DEV_TEXTS_BUILT.filter((t) => t !== text);
    fails(judgeProgram(program('dev', { texts: others })), new RegExp(`does not hold the development text "${esc(text)}"`));
    passes(judgeProgram(program('dev', { texts: others, wide: [text] })));
  }
});

test('the installed program holds no development text, in either encoding', () => {
  for (const text of DEV_TEXTS) {
    fails(judgeProgram(program('installed', { texts: [`a sentence with ${text} in it`] })), new RegExp(`development text "${esc(text)}"`));
    fails(judgeProgram(program('installed', { wide: [text] })), new RegExp(`development text "${esc(text)}".*UTF-16`));
  }
});

test('the installed program holds no development command text, reach full and pause old among them', () => {
  for (const text of DEV_COMMAND_TEXTS) {
    fails(judgeProgram(program('installed', { texts: [text] })), new RegExp(`development text "${esc(text)}"`));
    fails(judgeProgram(program('installed', { wide: [text] })), new RegExp(`development text "${esc(text)}".*UTF-16`));
  }
  // Inside a longer text too.
  for (const text of ['reach full', 'pause old']) {
    fails(judgeProgram(program('installed', { texts: [`a line with ${text} in it`] })), new RegExp(`development text "${esc(text)}"`));
  }
  // The development program wants each of them it holds, and none of stage 3's before the part that adds it.
  for (const text of DEV_COMMAND_TEXTS.filter((t) => DEV_TEXTS_BUILT.includes(t))) {
    fails(judgeProgram(program('dev', { texts: DEV_TEXTS_BUILT.filter((t) => t !== text) })), new RegExp(`does not hold the development text "${esc(text)}"`));
  }
  passes(judgeProgram(program('dev', { texts: DEV_TEXTS_BUILT })));
});

// ---- Failing closed ------------------------------------------------------------------------

test('no listing fails', () => {
  for (const listing of [null, undefined, '', '   \n\n']) {
    for (const role of KINDS) fails(judgeProgram({ ...program(role), listing }), /no listing/);
  }
});

test('a listing without the import tables fails', () => {
  fails(judgeProgram({ ...program('installed'), listing: listingOf(BASE, { header: false }) }), /no import tables/);
  fails(judgeProgram({ ...program('installed'), listing: 'objdump: prog.exe: file format not recognized' }), /no import tables/);
});

test('fewer than 10 DLLs fails, and a DLL named twice counts once', () => {
  // firstDlls(n) keeps n entries; kernel32 (named twice) is the first and last entry of BASE.
  const nine = plus(firstDlls(9), 'kernel32.dll', 'GetCurrentProcessId');
  assert.equal(readListing(listingOf(nine)).dlls.size, 9);
  fails(judgeProgram(program('installed', { imports: nine, bare: true })), /9 DLLs/);
  const ten = firstDlls(10);
  assert.equal(readListing(listingOf(ten)).dlls.size, 10);
  passes(judgeProgram(program('installed', { imports: ten })));
});

test('the known import must be seen by both readers, for every kind', () => {
  for (const role of KINDS) {
    const known = KNOWN_IMPORT[role];
    // An installed program's whole imports, so its known import is not added back.
    const whole = role === 'installed' ? withInstalled(minus(BASE, ...INSTALLED_NO_LOCK)) : BASE;
    const without = minus(whole, known);
    fails(judgeProgram(program(role, { imports: without, bare: true })), new RegExp(`does not import ${known}.*known`));
    fails(judgeProgram({ ...program(role), bytes: program(role, { imports: without, bare: true }).bytes }), new RegExp(`readers disagree.*${known}`));
    fails(judgeProgram({ ...program(role), listing: listingOf(without) }), new RegExp(known));
  }
});

test('the installed program makes no mutex: its core takes no named lock (step 2\'s security review, finding 4)', () => {
  passes(judgeProgram(program('installed')));
  for (const name of INSTALLED_NO_LOCK) {
    const whole = plus(withInstalled(minus(BASE, ...INSTALLED_NO_LOCK)), 'kernel32.dll', name);
    fails(judgeProgram(program('installed', { imports: whole, bare: true })), new RegExp(`imports ${name} .*no named lock`));
    // As text only, too.
    fails(judgeProgram(program('installed', { texts: [name] })), new RegExp(`holds ${name} as text.*no named lock`));
  }
  // The development build keeps its own lock, in the user's session space.
  passes(judgeProgram(program('dev')));
  assert.ok(Object.values(BASE).flat().includes('CreateMutexW'));
});

test('an import the bytes do not hold is a disagreement, whatever its name', () => {
  const listed = plus(BASE, 'ole32.dll', 'CoUninitialize');
  fails(judgeProgram({ ...program('installed'), listing: listingOf(listed) }), /readers disagree.*CoUninitialize/);
});

test('an unreadable line in the import tables fails', () => {
  for (const line of ['\tThe Import Address Table (difference found)', '\t00559c88  <none>  0000', '\tsomething else']) {
    fails(judgeProgram({ ...program('installed'), listing: listingOf(BASE, { extra: [line] }) }), /unreadable/);
  }
  // A name listed before any DLL is unreadable too.
  const early = listingOf(BASE).replace('\tDLL Name: KERNEL32.dll', '\t00559000  <none>  0000  Early\n\tDLL Name: KERNEL32.dll');
  fails(judgeProgram({ ...program('installed'), listing: early }), /unreadable|before any DLL/);
});

test('an import by ordinal fails: neither reader can name it', () => {
  const line = '\t00559d00     12  0000  <none>';
  fails(judgeProgram({ ...program('installed'), listing: listingOf(BASE, { extra: ['\tDLL Name: USER32.dll', line] }) }), /ordinal|unreadable/);
  const numbered = listingOf(BASE).replace('<none>  0000  PostMessageW', '   417  0000  PostMessageW');
  fails(judgeProgram({ ...program('installed'), listing: numbered }), /ordinal/);
});

test('a listing cut short in the import tables fails: what was cut is not judged', () => {
  // The last DLL imports by ordinal, which only the listing can show. Cut before it, nothing shows.
  const full = listingOf(BASE, { extra: [' 0055a000\t00559270 00000000 00000000 0055bb8c 0055a100', '',
    '\tDLL Name: comctl32.dll', '\tvma:     Ordinal  Hint  Member-Name  Bound-To', '\t0055a100     1700  <none> <none>', ''] });
  fails(judgeProgram({ ...program('installed'), listing: full }), /ordinal \(1700\)/);
  const cut = full.slice(0, full.indexOf('\tDLL Name: comctl32.dll'));
  fails(judgeProgram({ ...program('installed'), listing: cut }), /import tables end early/);
  // The closing row gone, though the next section follows.
  const unclosed = listingOf(BASE).replace(/^ [0-9a-f]+\t00000000 00000000 00000000 00000000 00000000\n/m, '');
  assert.notEqual(unclosed, listingOf(BASE));
  fails(judgeProgram({ ...program('installed'), listing: unclosed }), /import tables end early/);
  // A DLL listed after the closing row.
  const after = listingOf(BASE).replace('The Function Table', '\tDLL Name: late.dll\n\nThe Function Table');
  fails(judgeProgram({ ...program('installed'), listing: after }), /after the import tables' closing row/);
});

test('delay-loaded imports fail: objdump does not list them', () => {
  fails(judgeProgram({ ...program('installed'), listing: listingOf(BASE, { delay: 0x40 }) }), /delay/i);
  const gone = listingOf(BASE).replace(/^Entry d .*$/m, '');
  fails(judgeProgram({ ...program('installed'), listing: gone }), /delay/i);
});

test('no bytes, or bytes that are not a program, fail', () => {
  for (const bytes of [null, undefined, Buffer.alloc(0), Buffer.from('not a program at all')]) {
    fails(judgeProgram({ ...program('installed'), bytes }), /not a program|no bytes/);
  }
});

test('an unknown kind of program fails', () => {
  for (const role of ['', 'release', undefined]) fails(judgeProgram({ ...program('installed'), role }), /kind/);
});

// ---- The layout probe ------------------------------------------------------------------------

/** The layout probe's imports, as MinGW's gcc links a small C program: KERNEL32 and the C runtime. */
const PROBE_BASE = {
  'KERNEL32.dll': ['GetLastError', 'SetUnhandledExceptionFilter', 'VirtualQuery'],
  'api-ms-win-crt-runtime-l1-1-0.dll': ['exit', '_initterm'],
  'api-ms-win-crt-stdio-l1-1-0.dll': ['__acrt_iob_func', '__stdio_common_vfprintf'],
};

test('the layout probe passes with only KERNEL32 and the C runtime, and the first two lists judged', () => {
  passes(judgeProgram(program('probe', { imports: PROBE_BASE })));
  // MinGW's other kind links the older C runtime: two DLLs, so no count of DLLs is asked.
  passes(judgeProgram(program('probe', { imports: { 'KERNEL32.dll': ['SetUnhandledExceptionFilter'], 'msvcrt.dll': ['printf'] } })));
  fails(judgeProgram(program('probe', { imports: plus(PROBE_BASE, 'USER32.dll', 'GetMessageW') })), /imports from USER32.dll: the layout probe/);
  fails(judgeProgram(program('probe', { imports: minus(PROBE_BASE, 'SetUnhandledExceptionFilter') })), /does not import SetUnhandledExceptionFilter/);
  for (const name of [...NEVER_NAMES, ...REAL_ONLY]) {
    fails(judgeProgram(program('probe', { imports: plus(PROBE_BASE, 'KERNEL32.dll', name) })), new RegExp(`imports ${name}\\b`));
    fails(judgeProgram(program('probe', { imports: PROBE_BASE, texts: [`x${name}`] })), new RegExp(`${name} as text`));
  }
  fails(judgeProgram({ ...program('probe', { imports: PROBE_BASE }), realSink: true }), /only the installed program/);
  const cut = listingOf(PROBE_BASE).replace(/^ [0-9a-f]+\t00000000 00000000 00000000 00000000 00000000\n/m, '');
  fails(judgeProgram({ ...program('probe', { imports: PROBE_BASE }), listing: cut }), /end early/);
});

// ---- The system proof ----------------------------------------------------------------------

/** The names the built proof imports from each of the six DLLs whose names are fixed, as the review of Proof S took them. */
const PROOF_ADVAPI32 = ['StartServiceCtrlDispatcherW', 'RegisterServiceCtrlHandlerExW', 'SetServiceStatus', 'OpenProcessToken',
  'GetTokenInformation', 'IsWellKnownSid', 'DuplicateTokenEx', 'SetTokenInformation', 'CreateProcessAsUserW'];
const PROOF_USER32 = ['OpenDesktopW', 'SetThreadDesktop', 'OpenInputDesktop', 'GetUserObjectInformationW', 'CloseDesktop', 'RegisterHotKey',
  'UnregisterHotKey', 'PeekMessageW', 'EnumDisplaySettingsW', 'SetProcessDpiAwarenessContext'];
const PROOF_NTDLL = ['NtWriteFile', 'RtlNtStatusToDosError'];
const PROOF_D3D11 = ['D3D11CreateDevice'];
const PROOF_DXGI = ['CreateDXGIFactory1'];

/**
 * The system proof's imports, shaped as the optimised build holds them: the service calls, the
 * start as the system in the owner's session, the token calls for it, the session at the PC's
 * screen, the move to the secure desktop and the stop keys, the capture, the input desktop's
 * name, and the windows library's error type. Nine DLLs.
 */
const PROOF_BASE = {
  'KERNEL32.dll': ['CreateThread', 'GetLastError', 'WTSGetActiveConsoleSessionId'],
  'ADVAPI32.dll': PROOF_ADVAPI32,
  'USER32.dll': PROOF_USER32,
  'd3d11.dll': PROOF_D3D11,
  'dxgi.dll': PROOF_DXGI,
  'ntdll.dll': PROOF_NTDLL,
  'OLEAUT32.dll': ['GetErrorInfo', 'SysFreeString', 'SysStringLen'],
  'api-ms-win-core-synch-l1-2-0.dll': ['WaitOnAddress'],
  'msvcrt.dll': ['memcpy'],
};
const proofProgram = (options = {}) => program('proof', { imports: PROOF_BASE, ...options });
/**
 * What the proof must not hold: SendInput and LockWorkStation, every never name, the new never
 * names, any window, the open of another program, the switch of a token's rights, and the other
 * starts, pipes and reaches into other programs of PROOF_NEVER.
 */
const PROOF_ABSENT = [...NEVER_NAMES, 'SendInput', 'LockWorkStation', ...SYSTEM_NEVER,
  ...PROOF_NO_WINDOW, ...PROOF_NO_OTHER, ...TOKEN_RIGHTS_NEVER, ...PROOF_NEVER];
/** The proof's own names that every other kind of program must not hold. RegisterHotKey keeps its real sink rule. */
const PROOF_OWN = PROOF_ONLY.filter((name) => name !== 'RegisterHotKey');

test("the system proof's lists hold the plan's names", () => {
  assert.deepEqual(PROOF_ONLY, ['StartServiceCtrlDispatcherW', 'RegisterServiceCtrlHandlerExW', 'SetServiceStatus', 'CreateProcessAsUserW',
    'DuplicateTokenEx', 'SetTokenInformation', 'OpenDesktopW', 'SetThreadDesktop', 'RegisterHotKey', 'WTSGetActiveConsoleSessionId']);
  // The switch of a token's rights left the proof's list at its review: no program holds it.
  assert.deepEqual(TOKEN_RIGHTS_NEVER, ['AdjustTokenPrivileges']);
  assert.ok(!PROOF_ONLY.includes('AdjustTokenPrivileges'));
  assert.deepEqual(PROOF_NEVER, ['CreateProcessW', 'CreateProcessA', 'WinExec', 'CreateNamedPipeW', 'OpenThread', 'TerminateProcess',
    'Process32FirstW', 'Process32NextW']);
  // The six DLLs whose names are fixed, each list exactly the built program's.
  assert.deepEqual(Object.keys(PROOF_NAMES), ['advapi32.dll', 'user32.dll', 'ntdll.dll', 'd3d11.dll', 'dxgi.dll', 'oleaut32.dll']);
  assert.deepEqual(PROOF_NAMES['advapi32.dll'], PROOF_ADVAPI32);
  assert.deepEqual(PROOF_NAMES['user32.dll'], PROOF_USER32);
  assert.deepEqual(PROOF_NAMES['ntdll.dll'], PROOF_NTDLL);
  assert.deepEqual(PROOF_NAMES['d3d11.dll'], PROOF_D3D11);
  assert.deepEqual(PROOF_NAMES['dxgi.dll'], PROOF_DXGI);
  assert.equal(PROOF_NAMES['oleaut32.dll'], PROOF_OLEAUT32);
  for (const dll of Object.keys(PROOF_NAMES)) assert.ok(PROOF_DLLS.includes(dll), dll);
  // Every name the proof must import from them is on their lists, and none it must not hold is.
  const bounded = Object.values(PROOF_NAMES).flat();
  for (const name of PROOF_ONLY.filter((n) => n !== 'WTSGetActiveConsoleSessionId')) assert.ok(bounded.includes(name), name);
  for (const name of PROOF_ABSENT) assert.ok(!bounded.includes(name), name);
  assert.deepEqual(PROOF_NO_OTHER, ['OpenProcess']);
  assert.deepEqual(PROOF_OLEAUT32, ['GetErrorInfo', 'SysFreeString', 'SysStringLen']);
  assert.deepEqual(SYSTEM_NEVER, ['WriteProcessMemory', 'VirtualAllocEx', 'CreateRemoteThread', 'LogonUserW', 'ImpersonateLoggedOnUser',
    'ImpersonateNamedPipeClient', 'OpenThreadToken', 'SetThreadToken', 'CreateProcessWithTokenW', 'CreateProcessWithLogonW', 'ReadProcessMemory',
    'QueueUserAPC', 'SetThreadContext', 'SetSecurityInfo', 'SetNamedSecurityInfoW', 'SetUserObjectSecurity', 'OpenWindowStationW', 'CreateServiceW',
    'ChangeServiceConfigW', 'DeleteService', 'SendSAS', 'WTSLogoffSession', 'WTSDisconnectSession']);
  assert.deepEqual(PROOF_NO_WINDOW, ['CreateWindowExW', 'CreateWindowExA', 'RegisterClassExW', 'PostMessageW']);
  // Exactly the DLLs the optimised build holds, in lower case and with no pattern.
  assert.deepEqual(PROOF_DLLS, ['kernel32.dll', 'ntdll.dll', 'msvcrt.dll', 'api-ms-win-core-synch-l1-2-0.dll', 'advapi32.dll',
    'user32.dll', 'd3d11.dll', 'dxgi.dll', 'oleaut32.dll']);
  for (const dll of PROOF_DLLS) assert.ok(!dll.includes('*') && dll === dll.toLowerCase(), dll);
  assert.equal(KNOWN_IMPORT.proof, 'StartServiceCtrlDispatcherW');
  assert.ok(PROOF_ONLY.includes(KNOWN_IMPORT.proof));
  // The new never names are on no other list, and none is a name the proof needs.
  const others = [...NEVER_NAMES, ...REAL_ONLY, ...OWN_WINDOW_ONLY, ...PROOF_ONLY, ...PROOF_NO_OTHER];
  for (const name of SYSTEM_NEVER) assert.ok(!others.includes(name), name);
  assert.equal(new Set(SYSTEM_NEVER).size, SYSTEM_NEVER.length);
  // RegisterHotKey is the one the proof's role takes from the other lists. SetThreadDesktop was a
  // never name until step 3's Part A.
  assert.deepEqual(PROOF_ONLY.filter((name) => NEVER_NAMES.includes(name)), []);
  assert.deepEqual(PROOF_ONLY.filter((name) => REAL_ONLY.includes(name)), ['RegisterHotKey']);
});

test('the system proof passes with its own names', () => {
  passes(judgeProgram(proofProgram()));
  // Nine DLLs: the proof has an allowlist in place of the count of ten.
  assert.equal(readListing(listingOf(PROOF_BASE)).dlls.size, 9);
});

test('the system proof opens no other program: OpenProcess fails it, its own token read does not', () => {
  fails(judgeProgram(proofProgram({ imports: plus(PROOF_BASE, 'KERNEL32.dll', 'OpenProcess') })), /imports OpenProcess \(from kernel32.dll\): .*opens no other program/i);
  fails(judgeProgram(proofProgram({ texts: ['xOpenProcess'] })), /OpenProcess as text.*opens no other program/);
  // OpenProcessToken holds the name inside it, and is the proof's own token read (PROOF_BASE has it).
  passes(judgeProgram(proofProgram({ texts: ['OpenProcessToken'], wide: ['OpenProcessToken'] })));
  // Every other kind of program may still hold it: the target check reads the front window's process.
  passes(judgeProgram(program('dev', { imports: plus(BASE, 'KERNEL32.dll', 'OpenProcess'), texts: devTextsOf('dev') })));
});

test('the system proof imports from oleaut32 only the three names of the windows library\'s error type', () => {
  const { 'OLEAUT32.dll': _, ...rest } = PROOF_BASE;
  for (const dll of ['OLEAUT32.dll', 'oleaut32.dll']) passes(judgeProgram(proofProgram({ imports: { ...rest, [dll]: PROOF_OLEAUT32 } })));
  // Fewer is fine: the list says what may come from it, not what must.
  passes(judgeProgram(proofProgram({ imports: { ...rest, 'OLEAUT32.dll': ['SysFreeString'] } })));
  for (const name of ['SysAllocString', 'SysAllocStringLen', 'SetErrorInfo', 'VariantInit', 'SomeCall']) {
    fails(judgeProgram(proofProgram({ imports: plus(PROOF_BASE, 'OLEAUT32.dll', name) })),
      new RegExp(`imports ${name} from oleaut32.dll: .*only GetErrorInfo, SysFreeString, SysStringLen from it`, 'i'));
  }
  // The rule is the proof's: another kind of program may import more from it.
  passes(judgeProgram(program('dev', { imports: plus(BASE, 'oleaut32.dll', 'SysAllocStringLen'), texts: devTextsOf('dev') })));
});

test('the system proof must import each of its own names, seen by both readers', () => {
  for (const name of PROOF_ONLY) {
    const without = minus(PROOF_BASE, name);
    fails(judgeProgram(proofProgram({ imports: without })), new RegExp(`does not import ${name}\\b`));
    // Only objdump lists it.
    fails(judgeProgram({ ...proofProgram(), bytes: proofProgram({ imports: without }).bytes }), new RegExp(`readers disagree.*\\b${name}\\b`));
    // Only the bytes hold it.
    fails(judgeProgram({ ...proofProgram(), listing: listingOf(without) }), new RegExp(`\\b${name}\\b`));
  }
});

test('the system proof holds no input call, no never name, none of the new never names and no window', () => {
  for (const name of PROOF_ABSENT) {
    fails(judgeProgram(proofProgram({ imports: plus(PROOF_BASE, 'USER32.dll', name) })), new RegExp(`\\bimports ${name}\\b`));
    fails(judgeProgram(proofProgram({ texts: [`x${name}`] })), new RegExp(`\\b${name}\\b.*as text`));
    fails(judgeProgram(proofProgram({ wide: [name] })), new RegExp(`\\b${name}\\b.*UTF-16`));
  }
});

test('the system proof holds no development text, and is never built with the real sink', () => {
  for (const text of DEV_TEXTS) {
    fails(judgeProgram(proofProgram({ texts: [`a sentence with ${text} in it`] })), new RegExp(`development text "${esc(text)}"`));
    fails(judgeProgram(proofProgram({ wide: [text] })), new RegExp(`development text "${esc(text)}".*UTF-16`));
  }
  fails(judgeProgram({ ...proofProgram(), realSink: true }), /only the installed program/);
});

test('the system proof imports only from the DLLs on its allowlist', () => {
  for (const dll of ['shell32.dll', 'ws2_32.dll', 'WINHTTP.dll', 'ole32.dll', 'win32u.dll', 'api-ms-win', 'xapi-ms-win-core-x.dll',
    'WTSAPI32.dll', 'USERENV.dll', 'bcryptprimitives.dll', 'api-ms-win-crt-runtime-l1-1-0.dll', 'api-ms-win-core-winrt-error-l1-1-0.dll',
    'api-ms-win-core-synch-l1-2-1.dll', 'iphlpapi.dll', 'bcrypt.dll', 'crypt32.dll', 'ncrypt.dll', 'rpcrt4.dll']) {
    fails(judgeProgram(proofProgram({ imports: plus(PROOF_BASE, dll, 'SomeCall') })), new RegExp(`imports from ${esc(dll)}: .*proof`));
  }
  // Each DLL on the list, in either case, with one more name (but the six whose names are fixed).
  for (const dll of PROOF_DLLS.filter((d) => !Object.hasOwn(PROOF_NAMES, d))) {
    for (const name of [dll, dll.toUpperCase().replace(/\.DLL$/, '.dll')]) {
      passes(judgeProgram(proofProgram({ imports: plus(PROOF_BASE, name, 'SomeCall') })));
    }
  }
  assert.deepEqual(PROOF_DLLS.filter((d) => !Object.hasOwn(PROOF_NAMES, d)), ['kernel32.dll', 'msvcrt.dll', 'api-ms-win-core-synch-l1-2-0.dll']);
});

test('the system proof imports from advapi32, user32, ntdll, d3d11 and dxgi only the names of their lists', () => {
  const lists = { 'ADVAPI32.dll': PROOF_ADVAPI32, 'USER32.dll': PROOF_USER32, 'ntdll.dll': PROOF_NTDLL, 'd3d11.dll': PROOF_D3D11, 'dxgi.dll': PROOF_DXGI };
  // Another name from each, in either case of the DLL's name, fails the role, with the list in its reason.
  const others = ['SomeCall', 'RegOpenKeyExW', 'GetMessageW', 'NtCreateFile', 'D3D11On12CreateDevice', 'CreateDXGIFactory2', 'LoadImageW',
    'CryptAcquireContextW', 'NtQuerySystemInformation'];
  for (const [dll, list] of Object.entries(lists)) {
    for (const spelled of [dll, dll.toLowerCase(), dll.toUpperCase().replace(/\.DLL$/, '.dll')]) {
      const { [dll]: _, ...rest } = PROOF_BASE;
      for (const name of others) {
        fails(judgeProgram(proofProgram({ imports: { ...rest, [spelled]: [...list, name] } })),
          new RegExp(`imports ${name} from ${esc(dll.toLowerCase())}: the system proof may import only ${esc(list.join(', '))} from it`));
      }
    }
    // Each name of the list alone, and fewer: the list says what may come from it, not what must.
    const { [dll]: _, ...rest } = PROOF_BASE;
    for (const name of list) {
      const kept = PROOF_ONLY.filter((n) => list.includes(n));
      passes(judgeProgram(proofProgram({ imports: { ...rest, [dll]: [...new Set([...kept, name])] } })));
    }
  }
  // A name of one list from another of the five DLLs fails.
  fails(judgeProgram(proofProgram({ imports: plus(PROOF_BASE, 'USER32.dll', 'DuplicateTokenEx') })), /imports DuplicateTokenEx from user32\.dll: .*PROOF_NAMES/);
  fails(judgeProgram(proofProgram({ imports: plus(PROOF_BASE, 'ADVAPI32.dll', 'PeekMessageW') })), /imports PeekMessageW from advapi32\.dll: .*PROOF_NAMES/);
  // The rule is the proof's: another kind of program may import more from them.
  passes(judgeProgram(program('dev', { imports: plus(BASE, 'USER32.dll', 'LoadImageW'), texts: devTextsOf('dev') })));
});

test('the system proof holds none of PROOF_NEVER, from kernel32 or anywhere', () => {
  for (const name of PROOF_NEVER) {
    for (const dll of ['KERNEL32.dll', 'kernel32.dll', 'api-ms-win-core-synch-l1-2-0.dll', 'msvcrt.dll']) {
      fails(judgeProgram(proofProgram({ imports: plus(PROOF_BASE, dll, name) })), new RegExp(`imports ${name} \\(from ${esc(dll.toLowerCase())}\\): the system proof starts no program but by CreateProcessAsUserW`));
    }
    fails(judgeProgram(proofProgram({ texts: [`x${name}`] })), new RegExp(`holds ${name} as text.*starts no program but by CreateProcessAsUserW`));
    fails(judgeProgram(proofProgram({ wide: [name] })), new RegExp(`holds ${name} as UTF-16 text`));
  }
  // CreateProcessA is inside the proof's own start call, which is that other name.
  passes(judgeProgram(proofProgram({ texts: ['CreateProcessAsUserW'], wide: ['CreateProcessAsUserW'] })));
  fails(judgeProgram(proofProgram({ texts: ['CreateProcessA'] })), /holds CreateProcessA as text/);
  // The rule is the proof's: the helper's tray may still start Explorer.
  passes(judgeProgram(program('dev', { imports: plus(BASE, 'KERNEL32.dll', 'CreateProcessW', 'TerminateProcess'), texts: devTextsOf('dev') })));
});

test("no kind of program holds the switch of a token's rights", () => {
  for (const role of [...KINDS, 'probe', 'proof']) {
    const base = role === 'probe' ? PROBE_BASE : role === 'proof' ? PROOF_BASE : BASE;
    const realSink = role === 'installed';
    const extra = realSink ? { imports: plus(base, 'USER32.dll', ...REAL_ONLY) } : { imports: base };
    const make = (options) => ({ ...program(role, { ...extra, texts: devTextsOf(role), ...options }), realSink });
    for (const name of TOKEN_RIGHTS_NEVER) {
      fails(judgeProgram(make({ imports: plus(extra.imports, 'ADVAPI32.dll', name) })), new RegExp(`imports ${name} \\(from advapi32\\.dll\\): it switches a token's rights on`));
      fails(judgeProgram(make({ texts: [...devTextsOf(role), `x${name}`] })), new RegExp(`holds ${name} as text`));
      fails(judgeProgram(make({ wide: [name] })), new RegExp(`holds ${name} as UTF-16 text`));
    }
  }
});

test("every other kind of program holds none of the proof's own names but RegisterHotKey, and the installed build those of its own", () => {
  for (const role of [...KINDS, 'probe']) {
    const base = role === 'probe' ? PROBE_BASE : BASE;
    // From step 2's Part A the installed build may hold the proof's service, start and token names.
    for (const name of PROOF_OWN.filter((n) => role !== 'installed' || !INSTALLED_ONLY_NAMES.includes(n))) {
      fails(judgeProgram(program(role, { imports: plus(base, 'KERNEL32.dll', name) })), new RegExp(`\\bimports ${name}\\b`));
      fails(judgeProgram(program(role, { imports: base, texts: [...devTextsOf(role), `x${name}`] })), new RegExp(`\\b${name}\\b.*as text`));
      fails(judgeProgram(program(role, { imports: base, wide: [name] })), new RegExp(`\\b${name}\\b.*UTF-16`));
    }
  }
});

// ---- The command line ---------------------------------------------------------------------

/** Runs the fence's command line with `input` on standard input. */
const run = (args, input = '') => spawnSync(process.execPath, [FENCE, ...args], { input, encoding: 'utf8' });

test('the command line fails closed', () => {
  const good = listingOf(BASE);
  // No such file.
  let out = run(['program', '--role', 'installed', '--file', CARGO_TOML + '.missing'], good);
  assert.equal(out.status, 1, out.stdout + out.stderr);
  // A file that is not a program.
  out = run(['program', '--role', 'installed', '--file', CARGO_TOML], good);
  assert.equal(out.status, 1);
  assert.match(out.stdout + out.stderr, /not a program/);
  // An empty listing.
  out = run(['program', '--role', 'installed', '--file', CARGO_TOML], '');
  assert.equal(out.status, 1);
  assert.match(out.stdout + out.stderr, /no listing/);
  // Missing or unknown arguments.
  for (const args of [[], ['program'], ['program', '--role', 'dev'], ['program', '--file', CARGO_TOML], ['judge'],
    ['program', '--role', 'dev', '--file', CARGO_TOML, '--other']]) {
    assert.equal(run(args, good).status, 1, args.join(' '));
  }
  // The usage names every kind of program.
  assert.match(run([]).stderr, new RegExp(`--role ${ROLES.join('\\|')} `));
});

// ---- The source scan -------------------------------------------------------------------------

const INJECT_CFG = '#![cfg(feature = "inject")]\n';

const FEATURES = '[features]\n# The development build.\ndev = []\n# The real sink.\ninject = [\n    "windows/Win32_UI_Input_KeyboardAndMouse",\n    "windows/Win32_System_Shutdown",\n'
  + '    "windows/Win32_System_Services",\n    "windows/Win32_System_JobObjects",\n    "windows/Win32_System_Environment",\n    "windows/Win32_Security_Authorization",\n'
  + '    "windows/Win32_Graphics_Dwm",\n]\n';
const DEPENDENCIES = '[dependencies]\nserde_json = "1"\nwindows = { version = "0.101", features = [\n    "Win32_Foundation",\n    "Win32_UI_WindowsAndMessaging",\n] }\n';
const TOML = `[package]\nname = "rigwake-screen"\nversion = "0.4.0"\n\n${FEATURES}\n${DEPENDENCIES}`;

/** res/version.rc for a version of three numbers, as Part E writes it: one version block, nothing else. */
const rc = (version) => {
  const commas = `${version.replace(/\./g, ',')},0`;
  return '// The program\'s name and version, read by Windows. Nothing else.\n'
    + `1 VERSIONINFO\nFILEVERSION ${commas}\nPRODUCTVERSION ${commas}\nFILEOS 0x40004\nFILETYPE 0x1\nBEGIN\n`
    + '  BLOCK "StringFileInfo"\n  BEGIN\n    BLOCK "040904B0"\n    BEGIN\n'
    + `      VALUE "FileDescription", "RigWake Screen"\n      VALUE "FileVersion", "${version}"\n`
    + `      VALUE "ProductName", "RigWake Screen"\n      VALUE "ProductVersion", "${version}"\n`
    + '    END\n  END\n  BLOCK "VarFileInfo"\n  BEGIN\n    VALUE "Translation", 0x409, 1200\n  END\nEND\n';
};
const RC = rc('0.4.0');
const DEV_GUARD = '#[cfg(all(feature = "dev", feature = "inject"))]\ncompile_error!("the dev and inject features can\'t be built together");\n';
const TEST_GUARD = '#[cfg(all(test, feature = "inject"))]\ncompile_error!("no test program is built with the inject feature");\n';
const DOCTEST_GUARD = '#[cfg(all(doctest, feature = "inject"))]\ncompile_error!("no doc example is built with the inject feature");\n';
const LIB = `//! The units.\n\n// Two builds that can't be one.\n${DEV_GUARD}\n// No test program holds the real sink.\n${TEST_GUARD}\n`
  + `// Nor does a doc example.\n${DOCTEST_GUARD}\npub mod tray;\npub mod video;\n`;
const MAIN = `//! The program.\n#![cfg_attr(not(feature = "dev"), windows_subsystem = "windows")]\n\n${TEST_GUARD}\nfn main() {}\n`;

/**
 * The starter as Part D has it, with Part I's Explorer start: Explorer for a folder, handed no
 * standard handle, and the program itself for a part.
 */
const START = 'use std::process::{Child, Command, Stdio};\n'
  + 'pub fn open_folder(folder: &Path) {\n'
  + '    let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\\\Windows".into());\n'
  + '    let explorer = Path::new(&windows).join("explorer.exe");\n'
  + '    let _ = Command::new(explorer).arg(folder).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();\n'
  + '}\n'
  + 'pub fn start_part(part: Part, ends: PartEnds) -> io::Result<Child> {\n'
  + '    let own = std::env::current_exe()?;\n'
  + '    Command::new(own).arg(part.word()).stdin(Stdio::from(ends.reads)).stdout(Stdio::from(ends.writes)).stderr(Stdio::null()).spawn()\n'
  + '}\n';

/** The pipe as Part D has it: the standard library's call, in its one file. */
const PIPE = 'use std::io::{self, PipeReader, PipeWriter};\npub fn pair() -> io::Result<(PipeReader, PipeWriter)> { io::pipe() }\n';

/**
 * A made-up crate shaped like today's helper: the tray posts to its own window, the starter opens a
 * folder and starts a part, the pipe file makes a pipe, nvenc_sys.rs loads NVIDIA's library and
 * holds the function-pointer types, and the inject feature and its three guards are in place.
 * `files` adds or (with null) removes files; `top` adds names at the crate's top level.
 */
function crate(files = {}, top = []) {
  const all = {
    'Cargo.toml': TOML,
    'src/lib.rs': LIB,
    'src/main.rs': MAIN,
    'src/tray.rs': 'use windows::Win32::UI::WindowsAndMessaging::PostMessageW;\n'
      + 'extern "system" fn window_proc(window: HWND) -> LRESULT { todo!() }\n'
      + 'const TIP_NAME: &str = "RigWake screen (dev)";\n',
    'src/face.rs': 'fn open(folder: &Path) { crate::start::open_folder(folder); }\n',
    'src/start.rs': START,
    'src/pipe.rs': PIPE,
    'res/version.rc': RC,
    'src/video/nvenc_sys.rs': 'use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};\n'
      + 'type GetMax = unsafe extern "system" fn(version: *mut u32) -> u32;\n'
      + 'fn vectors() -> &\'static str { include_str!("../../screen-vectors.json") }\n'
      + 'fn get(address: *mut c_void) -> GetMax { unsafe { std::mem::transmute(address) } }\n',
    ...files,
  };
  for (const [path, text] of Object.entries(all)) if (text === null) delete all[path];
  const names = new Set([...Object.keys(all).map((path) => path.split('/')[0]), ...top]);
  return { files: new Map(Object.entries(all)), top: names };
}

/** Writes a crate's files under `root` (a fresh folder), for readCrate. */
function writeCrate(root, files) {
  for (const [path, text] of Object.entries(files)) {
    mkdirSync(dirname(join(root, path)), { recursive: true });
    writeFileSync(join(root, path), text);
  }
}

/** A fresh folder under the system's temporary folder, removed after `body`. */
function withFolder(body) {
  const root = mkdtempSync(join(tmpdir(), 'screen-fence-'));
  try {
    body(root);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

const scanPasses = (result) => {
  assert.deepEqual(result.reasons, [], 'no reasons');
  assert.equal(result.pass, true);
};
const scanFails = (result, pattern) => {
  assert.equal(result.pass, false, `fails (${pattern})`);
  assert.ok(result.reasons.some((reason) => pattern.test(reason)), `a reason matches ${pattern}: ${result.reasons.join(' | ')}`);
};

/**
 * A made-up signal/ask.rs as the open source plan's step 2 has it: behind the away gate, the site's
 * address read from the one file by the installed build, and the stand-in in every other build.
 */
const ASK_SITE = `#[cfg(feature = "inject")]\nconst SITE_TEXT: &str = include_str!("../../../site-address.txt");\n`;
const ASK_STAND_IN = `#[cfg(not(feature = "inject"))]\nconst SITE_TEXT: &str = "https://${SITE_STAND_IN}";\n`;
const ASK = `#![cfg(any(feature="dev",feature="inject"))]\n${ASK_SITE}${ASK_STAND_IN}`;
/** What a made-up file at `path` needs besides its gate: signal/ask.rs its two lines of the site's address. */
const siteOf = (path) => (path === SITE_FILE ? `${ASK_SITE}${ASK_STAND_IN}` : '');

test('the helper source passes the scan today', () => {
  const real = readCrate(CRATE);
  for (const path of ['Cargo.toml', 'src/lib.rs', 'src/main.rs', 'src/tray.rs', 'src/video/nvenc_sys.rs', 'layout/nvenc_layout.c']) {
    assert.ok(real.files.has(path), `${path} was read`);
  }
  assert.deepEqual(real.configs, [], 'no cargo setting or toolchain file in the crate or above it');
  scanPasses(scanCrate(real));
});

test('the system proof source passes the scan, read with the helper', () => {
  const real = readCrate(CRATE);
  const proof = 'proofs/system-proof/';
  for (const name of ['Cargo.toml', 'Cargo.lock', 'src/main.rs', 'src/win.rs', 'src/lines.rs']) {
    assert.ok(real.files.has(`${proof}${name}`), `${proof}${name} was read`);
  }
  // Its build and its hashes are not read: cargo and the build action write them.
  for (const path of real.files.keys()) {
    assert.ok(!path.startsWith(`${proof}target/`) && !path.startsWith(`${proof}out/`), `${path} is not read`);
  }
  scanPasses(scanCrate(real));
});

test('a made-up crate shaped like today passes', () => {
  scanPasses(scanCrate(crate()));
});

test("the Timer's two calls: the sleep in one installed file, and only that file's timer wakes the PC", () => {
  // Design: docs/superpowers/specs/2026-12-23-rigwake-timer-design.md, rule 12. No build Claude runs
  // holds the sleep call, and the video thread's timer, which every build has, never wakes the PC.
  assert.equal(POWER_FILE, 'src/local/power.rs');
  assert.ok(INJECT_FILES.includes(POWER_FILE));
  const sleeps = `${INJECT_CFG}fn sleep() { SetSuspendState(0, 0, 0); }\n`;
  scanPasses(scanCrate(crate({ [POWER_FILE]: sleeps })));
  // Not in the real sink's other files either, nor in a comment of any other.
  for (const path of INJECT_FILES.filter((file) => file !== POWER_FILE)) {
    scanFails(scanCrate(crate({ [path]: sleeps })), new RegExp(`${path}.*SetSuspendState.*only src/local/power.rs may`));
  }
  scanFails(scanCrate(crate({ 'src/timer.rs': '// not SetSuspendState\n' })), /src\/timer.rs.*SetSuspendState/);
  // Its three words are pinned: no hibernate, nothing forced, and the wake timer left on. So the call is
  // only imported by its own name and made there: no other name for it, and no copy of it.
  const power = (line) => scanCrate(crate({ [POWER_FILE]: `${INJECT_CFG}${line}\n${sleeps.slice(INJECT_CFG.length)}` }));
  scanPasses(power('use windows::Win32::System::Power::SetSuspendState;\n// SetSuspendState puts it to sleep.'));
  for (const words of ['1, 0, 0', '0, 1, 0', '0, 0, 1', '1, 1, 1', 'deep, 0, 0', '1 /* (0, 0, 0) */, 0, 0', '']) {
    scanFails(power(`fn other() { SetSuspendState(${words}); }`), /src\/local\/power.rs.*SetSuspendState.*0, 0, 0/);
  }
  scanFails(power('fn other() { SetSuspendState /* (0, 0, 0) */ (1, 0, 0); }'), /src\/local\/power.rs.*0, 0, 0/);
  scanFails(power('use windows::Win32::System::Power::SetSuspendState as X;'), /src\/local\/power.rs.*0, 0, 0/);
  scanFails(power('const X: Call = SetSuspendState;'), /src\/local\/power.rs.*0, 0, 0/);
  // The windows library's other call that sleeps the PC is in no file and no program.
  assert.ok(NEVER_ADDED.includes('SetSystemPowerState'));
  scanFails(scanCrate(crate({ [POWER_FILE]: `${INJECT_CFG}fn sleep() { SetSystemPowerState(true, false); }\n` })), /SetSystemPowerState.*never/);
  // The timers.
  const sets = (wakes) => `fn set() { SetWaitableTimer(self.0, &due, 0, None, None, ${wakes}); }\n`;
  scanPasses(scanCrate(crate({ [POWER_FILE]: INJECT_CFG + sets(true), 'src/video/mod.rs': sets(false) })));
  scanFails(scanCrate(crate({ 'src/video/mod.rs': sets(true) })), /src\/video\/mod.rs.*wake timer/);
  scanFails(scanCrate(crate({ 'src/video/mod.rs': sets('wakes') })), /src\/video\/mod.rs.*wake timer/);
  // A comment is no flag.
  for (const flag of ['true /* , false ) */', 'true // , false )\n']) {
    scanFails(scanCrate(crate({ 'src/video/mod.rs': sets(flag) })), /src\/video\/mod.rs.*wake timer/);
  }
  scanPasses(scanCrate(crate({ 'src/video/mod.rs': sets('/* no wake */ false') })));
  scanFails(scanCrate(crate({ 'src/timer.rs': sets(false) })), /src\/timer.rs.*SetWaitableTimer/);
  // The video thread's file imports the call by its own name and makes it there: no other name for it,
  // and no copy of it, which could then be called with the flag on.
  const video = (line) => scanCrate(crate({ 'src/video/mod.rs': `${line}\n${sets(false)}` }));
  scanPasses(video('use windows::Win32::System::Threading::{SetWaitableTimer, TIMER_ALL_ACCESS};'));
  scanFails(video('use windows::Win32::System::Threading::{SetWaitableTimer as X, TIMER_ALL_ACCESS};'), /src\/video\/mod.rs.*wake timer/);
  scanFails(video('const X: Call = SetWaitableTimer;'), /src\/video\/mod.rs.*wake timer/);
  // The Timer's file holds none of the real sink's other calls: it sends no key and locks nothing.
  for (const name of REAL_ONLY.filter((n) => n !== 'SetSuspendState')) {
    scanFails(scanCrate(crate({ [POWER_FILE]: `${INJECT_CFG}fn x() { ${name}(); }\n` })), new RegExp(`${POWER_FILE}.*${name}`));
  }
});

test('the real only names live in the four inject-only files, each behind inject', () => {
  const gated = (name) => `${INJECT_CFG}use windows::Win32::UI::Input::KeyboardAndMouse::${name};\n`;
  scanPasses(scanCrate(crate({ 'src/input/inject.rs': `// The real sink.\n\n${gated('SendInput')}` })));
  scanPasses(scanCrate(crate({ 'src/local/hotkey.rs': `${gated('RegisterHotKey')}fn give_back() { UnregisterHotKey(None, 1); }\n` })));
  scanPasses(scanCrate(crate({ 'src/local/lock.rs': gated('LockWorkStation') })));
  for (const name of REAL_ONLY) {
    scanFails(scanCrate(crate({ 'src/app.rs': `fn x() { ${name}(); }\n` })), new RegExp(`src/app.rs.*${name}`));
    scanFails(scanCrate(crate({ 'src/session.rs': `// We never call ${name} here.\n` })), new RegExp(`src/session.rs.*${name}`));
    scanFails(scanCrate(crate({ 'src/local/askwin.rs': gated(name) })), new RegExp(`src/local/askwin.rs.*${name}`));
    // In the right file, but not behind inject.
    scanFails(scanCrate(crate({ 'src/input/inject.rs': `use x::${name};\n` })), /src\/input\/inject.rs.*behind/);
  }
  // UnregisterHotKey is another name, not a real only one. Since step 2's security review (finding
  // 6) it has a pin of its own, to the stop thread's file, and that is its only reason.
  const other = scanCrate(crate({ 'src/app.rs': '// UnregisterHotKey gives the keys back.\n' }));
  assert.deepEqual(other.reasons, ['src/app.rs:1 names UnregisterHotKey, which only src/local/hotkey.rs may']);
});

test('the stop thread has no window: its file makes none, posts nothing and names none in its calls', () => {
  const file = (body) => crate({ [HOTKEY_FILE]: `${INJECT_CFG}${body}` });
  const thread = [
    'fn register(id: i32) { unsafe { RegisterHotKey(None, id, HOT_KEY_MODIFIERS(1), 8) }; }',
    'fn give_back(id: i32) { unsafe { UnregisterHotKey(None, id) }; }',
    'fn read(message: &mut MSG) { unsafe { PeekMessageW(message, None, 0, 0, PM_REMOVE) }; }',
    '// No window: the hotkeys come to this thread\'s own queue.',
  ].join('\n');
  scanPasses(scanCrate(file(`${thread}\n`)));
  for (const name of HOTKEY_NO_WINDOW) {
    scanFails(scanCrate(file(`${thread}\nfn x() { ${name}(); }\n`)), new RegExp(`src/local/hotkey.rs.*${name}.*no window`));
    // In a comment too: the scan reads the file as text.
    scanFails(scanCrate(file(`${thread}\n// ${name}\n`)), new RegExp(`src/local/hotkey.rs.*${name}`));
  }
  for (const call of ['RegisterHotKey(Some(window), 1, HOT_KEY_MODIFIERS(1), 8)', 'UnregisterHotKey(Some(window), 1)', 'UnregisterHotKey(window, 1)',
    'PeekMessageW(message, Some(window), 0, 0, PM_REMOVE)', 'PeekMessageW(message, window, 0, 0, PM_REMOVE)']) {
    scanFails(scanCrate(file(`${thread}\nfn x() { unsafe { ${call} }; }\n`)), /src\/local\/hotkey.rs.*with a window/);
  }
  // No message is posted to a thread either: the never list has the two calls for it.
  for (const name of ['PostThreadMessageW', 'PostThreadMessageA']) {
    assert.ok(NEVER_NAMES.includes(name), name);
    scanFails(scanCrate(file(`${thread}\n// ${name}\n`)), new RegExp(`src/local/hotkey.rs.*${name}`));
  }
  // The real file passes today.
  scanPasses(scanCrate(readCrate(CRATE)));
  const real = readCrate(CRATE).files.get(HOTKEY_FILE);
  assert.ok(real.includes('RegisterHotKey(None,'));
  // Step 3, Part F: one file for both stop threads, told its desktop as a word. The secure desktop's
  // goes there as its first act, by the desktop file's own steps, before its queue is made. Neither
  // desktop is written into what the thread says.
  assert.match(real, /pub fn start\(desk: StopDesk, /);
  const born = real.slice(real.indexOf('.spawn('));
  const [post, queue] = ['desk::take_post()', 'make_queue();'].map((act) => born.indexOf(act));
  assert.ok(post >= 0 && post < queue, `${post} ${queue}`);
  assert.equal(real.match(/desk::take_post\(\)/g).length, 1);
  assert.equal(real.match(/StopDesk::(Normal|Secure)/g).length, 1, 'only the choice to go there names a desktop');
});

test('every file under local/ and the real sink file start behind inject', () => {
  scanFails(scanCrate(crate({ 'src/local/mod.rs': 'pub mod hotkey;\n' })), /src\/local\/mod.rs.*behind/);
  scanFails(scanCrate(crate({ 'src/input/inject.rs': 'fn x() {}\n' + INJECT_CFG })), /src\/input\/inject.rs.*behind/);
  scanFails(scanCrate(crate({ 'src/local/lock.rs': '#![cfg(feature = "dev")]\n' })), /behind/);
  scanPasses(scanCrate(crate({ 'src/local/mod.rs': `// The PC's own windows.\n\n${INJECT_CFG}pub mod hotkey;\n` })));
  scanPasses(scanCrate(crate({ 'src/local/askwin.rs': '#![cfg(feature="inject")]\nfn x() {}\n' })));
});

test('a module file under input/inject/ is inject-only too: behind inject, with no test', () => {
  // inject.rs can declare `mod tests;`, which cargo reads from src/input/inject/tests.rs.
  const parent = `${INJECT_CFG}pub fn press() {}\nmod tests;\n`;
  scanFails(scanCrate(crate({ 'src/input/inject.rs': parent, 'src/input/inject/tests.rs': '#[test]\nfn presses() { super::press(); }\n' })),
    /src\/input\/inject\/tests.rs.*test/);
  scanFails(scanCrate(crate({ 'src/input/inject.rs': parent, 'src/input/inject/tests.rs': 'fn helper() {}\n' })),
    /src\/input\/inject\/tests.rs.*behind/);
  scanPasses(scanCrate(crate({ 'src/input/inject.rs': parent, 'src/input/inject/tests.rs': `${INJECT_CFG}fn helper() {}\n` })));
});

test('file and folder names are judged in any case, as Windows and cargo read them', () => {
  for (const name of ['Build.rs', 'BUILD.RS', 'Tests', 'Examples', 'Benches']) scanFails(scanCrate(crate({}, [name])), new RegExp(name));
  scanFails(scanCrate(crate({ 'src/Bin/other.rs': 'fn main() {}\n' })), /src\/Bin/);
  scanFails(scanCrate(crate({ 'src/Input/Inject.rs': `${INJECT_CFG}#[test]\nfn t() {}\n` })), /src\/Input\/Inject.rs.*test/);
  scanFails(scanCrate(crate({ 'src/Local/askwin.rs': 'fn x() {}\n' })), /src\/Local\/askwin.rs.*behind/);
  scanFails(scanCrate(crate({ 'src/app.rs': 'fn x() {}\n', 'src/Tray2.rs': 'PostMessageW(w);\n' })), /src\/Tray2.rs.*PostMessageW/);
  scanFails(scanCrate(crate({ 'proofs/av-stub/Tests/t.rs': 'fn t() {}\n' })), /proofs\/av-stub\/Tests/);
  scanPasses(scanCrate(crate({ 'src/Input/Inject.rs': `${INJECT_CFG}use x::SendInput;\n` })));
});

test('no never name appears anywhere in the source or the proofs', () => {
  for (const name of [...NEVER_FUNCTIONS, ...NEVER_ADDED]) {
    scanFails(scanCrate(crate({ 'src/app.rs': `use windows::Win32::UI::WindowsAndMessaging::${name};\n` })), new RegExp(`src/app.rs.*\\b${name}\\b`));
    scanFails(scanCrate(crate({ 'src/input/inject.rs': `${INJECT_CFG}// not ${name} either\n` })), new RegExp(name));
    scanFails(scanCrate(crate({ 'proofs/av-stub/src/main.rs': `fn main() { ${name}(); }\n` })), new RegExp(`proofs/av-stub.*${name}`));
  }
  for (const text of ['Windows.UI.Input.Preview.Injection.InputInjector', 'inputinjector']) {
    scanFails(scanCrate(crate({ 'src/app.rs': `const C: &str = "${text}";\n` })), /InputInjector/);
  }
  for (const dll of ['win32u.dll', 'W!("OLEACC")', 'UIAutomationCore']) {
    scanFails(scanCrate(crate({ 'src/app.rs': `// ${dll}\n` })), /never DLL/);
  }
  // A longer word that holds a never name is another word.
  scanPasses(scanCrate(crate({ 'src/app.rs': 'fn x() { GetClipCursor(); }\n// Win32UI and win32utils\n' })));
});

test('UI Automation and MSAA are named nowhere: through COM they drive other programs with no import', () => {
  for (const text of ['use windows::Win32::UI::Accessibility::{CUIAutomation, IUIAutomation};\n', 'let a: IAccessible = x;\n',
    'CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)\n']) {
    scanFails(scanCrate(crate({ 'src/app.rs': text })), /src\/app.rs.*UI Automation/);
  }
});

test('only start.rs starts another program', () => {
  const starts = [
    'use std::process::Command;\nfn x() { let _ = Command::new("cmd.exe").spawn(); }\n',
    'use std::process::{Command as Run};\n',
    'type Start = std::process::Command;\n',
    'unsafe { CreateProcessW(None, cmd, None, None, false, 0, None, None, &si, &mut pi) };\n',
    'unsafe { ShellExecuteW(None, w!("open"), file, None, None, SW_SHOW) };\n',
    'unsafe { WinExec(s!("x"), 0) };\n',
  ];
  for (const path of ['src/app.rs', 'src/tray.rs', 'src/face.rs', 'src/pipe.rs', 'src/ask.rs', 'src/desk.rs']) {
    for (const text of starts) scanFails(scanCrate(crate({ [path]: text })), new RegExp(`${esc(path)}.*starts another program`));
  }
  // The process id and exit, a child the starter gave back, and names that only end in Command,
  // are not a start.
  scanPasses(scanCrate(crate({ 'src/app.rs': 'fn x() -> u32 { std::process::id() }\nenum TestCommand { Stop }\nstruct VideoCommand;\nfn k(c: &mut std::process::Child) { let _ = c.kill(); }\n' })));
});

test('a start is only of Explorer or the program itself', () => {
  scanPasses(scanCrate(crate()));
  const odd = [
    // Another program by name, by a path made elsewhere, or by a word in a variable.
    START.replace('Command::new(explorer)', 'Command::new("cmd.exe")'),
    START.replace('Command::new(own)', 'Command::new(program)'),
    START.replace('Command::new(own)', 'Command::new(own.with_file_name("other.exe"))'),
    START.replace('join("explorer.exe")', 'join("cmd.exe")'),
    START.replace('let own = std::env::current_exe()?;', 'let own = std::env::var_os("PART").unwrap();'),
    // A third start, or a second binding of either name.
    `${START}fn more() { let _ = Command::new(own).spawn(); }\n`,
    `${START}fn again() { let own = std::env::current_exe()?; }\n`,
    // Another way to start one, in the starter too.
    `${START}fn other() { unsafe { CreateProcessW(None, cmd, None, None, false, 0, None, None, &si, &mut pi) }; }\n`,
    `${START}fn other() { unsafe { ShellExecuteW(None, w!("open"), file, None, None, SW_SHOW) }; }\n`,
  ];
  for (const text of odd) scanFails(scanCrate(crate({ 'src/start.rs': text })), /src\/start.rs/);
});

test('the pipe call is only in src/pipe.rs', () => {
  scanPasses(scanCrate(crate()));
  const calls = [
    'fn x() { let (r, w) = std::io::pipe().unwrap(); }\n',
    'use std::io::pipe;\n',
    'use std::io::pipe as make;\n',
    'use std::io::{Read, pipe};\n',
    'use std::io::{\n    self,\n    pipe,\n};\n',
    'fn x() { let ends = io::pipe(); }\n',
  ];
  for (const path of ['src/app.rs', 'src/start.rs', 'src/face.rs', 'src/ask.rs', 'src/desk.rs']) {
    for (const text of calls) scanFails(scanCrate(crate({ [path]: text })), new RegExp(`${esc(path)}.*pipe`));
  }
  // Its two ends may be handed on and named anywhere; a word that only holds "pipe" is another word.
  scanPasses(scanCrate(crate({ 'src/app.rs': 'use std::io::{PipeReader, PipeWriter};\nfn f(r: PipeReader, w: PipeWriter) {}\n// the face\'s pipe ends.\nfn pipeline() {}\n' })));
});

test('a named pipe or an impersonation call is refused anywhere under src/', () => {
  for (const name of PIPE_NEVER) {
    for (const path of ['src/app.rs', PIPE_FILE, STARTER_FILE, 'src/face.rs', 'src/ask.rs', 'src/desk.rs']) {
      scanFails(scanCrate(crate({ [path]: `fn x() { unsafe { ${name}(a, b) }; }\n` })), new RegExp(`${esc(path)}.*\\b${name}\\b`));
      scanFails(scanCrate(crate({ [path]: `// not ${name} either\n` })), new RegExp(`\\b${name}\\b`));
    }
  }
  // The named pipes' own folder, in a string or a comment.
  for (const text of ['const P: &str = "\\\\\\\\.\\\\pipe\\\\rigwake";\n', 'const P: &str = r"\\\\.\\pipe\\x";\n', '// \\\\.\\PIPE\\x\n']) {
    scanFails(scanCrate(crate({ 'src/pipe.rs': text })), /named pipe/);
  }
  // The windows library's part for pipes is not one the crate may turn on.
  scanFails(scanCrate(crate({ 'Cargo.toml': TOML.replace('"Win32_Foundation",', '"Win32_Foundation",\n    "Win32_System_Pipes",') })), /Win32_System_Pipes/);
});

test('the split development program holds no real only or proof only name', () => {
  // The fence refuses them for the role dev already; here for the split build's core and face, one program.
  for (const name of [...REAL_ONLY, ...PROOF_ONLY]) {
    fails(judgeProgram(program('dev', { imports: plus(BASE, 'KERNEL32.dll', name) })), new RegExp(`\\b${name}\\b`));
    fails(judgeProgram(program('dev', { imports: BASE, texts: [...DEV_TEXTS_BUILT, `x${name}`] })), new RegExp(`\\b${name}\\b`));
  }
});

test("the layout probe's C source names no never call, no real only call and no loader", () => {
  const probe = '#include <stdio.h>\n#include "nvEncodeAPI.h"\nint main(void) { printf("%d\\n", 1); return 0; }\n';
  scanPasses(scanCrate(crate({ 'layout/nvenc_layout.c': probe })));
  for (const [text, pattern] of [['keybd_event(0, 0, 0, 0);', /keybd_event/], ['SendInput(1, &in, sizeof in);', /SendInput/],
    ['LoadLibraryA("user32.dll");', /LoadLibrary/], ['__asm__("syscall");', /assembly/], ['system("powershell -c x");', /powershell/]]) {
    scanFails(scanCrate(crate({ 'layout/nvenc_layout.c': probe.replace('return 0;', `${text} return 0;`) })), pattern);
  }
});

test('PostMessageW is only in tray.rs and under local/', () => {
  scanFails(scanCrate(crate({ 'src/session.rs': 'use windows::Win32::UI::WindowsAndMessaging::PostMessageW;\n' })), /src\/session.rs.*PostMessageW/);
  scanFails(scanCrate(crate({ 'src/input/inject.rs': `${INJECT_CFG}PostMessageW(x);\n` })), /PostMessageW/);
  scanPasses(scanCrate(crate({ 'src/local/askwin.rs': `${INJECT_CFG}PostMessageW(own_window);\n` })));
  // Part H: the stop thread has no window, so its file may not post.
  scanFails(scanCrate(crate({ 'src/local/hotkey.rs': `${INJECT_CFG}PostMessageW(own_window);\n` })), /src\/local\/hotkey.rs.*PostMessageW.*no window/);
});

test('GetProcAddress and LoadLibrary are only in video/nvenc_sys.rs', () => {
  scanFails(scanCrate(crate({ 'src/app.rs': 'GetProcAddress(m, s!("x"));\n' })), /src\/app.rs.*GetProcAddress/);
  for (const name of ['LoadLibraryW', 'LoadLibraryExA', 'LoadLibrary']) {
    scanFails(scanCrate(crate({ 'src/video/nvenc.rs': `${name}(w!("x.dll"));\n` })), /src\/video\/nvenc.rs.*LoadLibrary/);
  }
  scanPasses(scanCrate(crate({ 'src/app.rs': 'const F: u32 = LOAD_LIBRARY_SEARCH_SYSTEM32.0;\n' })));
});

test("the desktops part's calls that act are never names, and its reads are not (proof 4 review)", () => {
  // Win32_System_StationsAndDesktops, switched on in every build for proof 4, holds these as well.
  // SetThreadDesktop left the group at full access, build step 3, Part A: the installed build moves
  // its own threads with it, from one file (the design's "The fence"). The rest stay.
  assert.deepEqual(DESKTOP_ACTS, ['SwitchDesktop', 'CreateDesktopA', 'CreateDesktopW', 'CreateDesktopExA',
    'CreateDesktopExW', 'CreateWindowStationA', 'CreateWindowStationW', 'SetProcessWindowStation', 'SetUserObjectInformationA',
    'SetUserObjectInformationW']);
  for (const name of DESKTOP_ACTS) assert.ok(NEVER_ADDED.includes(name), name);
  for (const name of TARGET_READS) assert.ok(!NEVER_NAMES.includes(name), `${name} only reads`);
  // A program that reads the input desktop's name passes. One that imports or holds a call that acts fails.
  passes(judgeProgram(program('dev', { imports: plus(BASE, 'USER32.dll', 'OpenInputDesktop', 'GetUserObjectInformationW', 'CloseDesktop') })));
  for (const role of KINDS) {
    for (const name of DESKTOP_ACTS) {
      fails(judgeProgram(program(role, { imports: plus(BASE, 'USER32.dll', name) })), new RegExp(`\\bimports ${name}\\b.*never`));
      fails(judgeProgram(program(role, { texts: [...devTextsOf(role), name] })), new RegExp(`\\b${name}\\b.*as text`));
      fails(judgeProgram(program(role, { wide: [name] })), new RegExp(`\\b${name}\\b.*as UTF-16 text`));
    }
  }
  // The source names none, not even the target check's own file, not even in a comment. Nor Part
  // F's table of the changes of desktop, which moves no thread and switches no desktop.
  for (const name of DESKTOP_ACTS) {
    scanFails(scanCrate(crate({ [TARGET_FILE]: `// not ${name}\n` })), new RegExp(`src/input/target.rs.*\\b${name}\\b.*never`));
    scanFails(scanCrate(crate({ 'src/desk.rs': `fn x() { unsafe { ${name}(a) }; }\n` })), new RegExp(`src/desk.rs.*\\b${name}\\b.*never`));
    // Nor the one file that moves a thread, step 3's desktop file.
    scanFails(scanCrate(crate({ [DESK_FILE]: `${INJECT_CFG}fn x() { unsafe { ${name}(a) }; }\n` })), new RegExp(`${esc(DESK_FILE)}.*\\b${name}\\b.*never`));
  }
  // The installed program with the real sink, the probe and the system proof are refused them as well.
  for (const name of DESKTOP_ACTS) {
    const installed = program('installed', { imports: plus(BASE, 'USER32.dll', ...REAL_ONLY, name) });
    fails(judgeProgram({ ...installed, realSink: true }), new RegExp(`\\bimports ${name}\\b.*never`));
    fails(judgeProgram(program('probe', { imports: plus(PROBE_BASE, 'USER32.dll', name) })), new RegExp(`\\bimports ${name}\\b.*never`));
    fails(judgeProgram(proofProgram({ imports: plus(PROOF_BASE, 'USER32.dll', name) })), new RegExp(`\\bimports ${name}\\b.*never`));
  }
});

test("the time part's calls that act are never names, and its reads are not (stage 2 step 2 review)", () => {
  // Win32_System_Time, switched on in every build for the tray's local time, holds these as well.
  assert.deepEqual(TIME_ACTS, ['SetTimeZoneInformation', 'SetDynamicTimeZoneInformation']);
  for (const name of TIME_ACTS) assert.ok(NEVER_ADDED.includes(name), name);
  assert.ok(WINDOWS_PARTS.includes('Win32_System_Time'));
  // A program that reads the local time passes. One that imports or holds a call that acts fails.
  passes(judgeProgram(program('dev', { imports: plus(BASE, 'KERNEL32.dll', 'FileTimeToSystemTime', 'SystemTimeToTzSpecificLocalTime') })));
  for (const role of KINDS) {
    for (const name of TIME_ACTS) {
      fails(judgeProgram(program(role, { imports: plus(BASE, 'KERNEL32.dll', name) })), new RegExp(`\\bimports ${name}\\b.*never`));
      fails(judgeProgram(program(role, { texts: [...devTextsOf(role), name] })), new RegExp(`\\b${name}\\b.*as text`));
    }
  }
  // The source names neither, not even in a comment.
  for (const name of TIME_ACTS) {
    scanFails(scanCrate(crate({ 'src/tray.rs': `// not ${name}\n` })), new RegExp(`src/tray.rs.*\\b${name}\\b.*never`));
  }
});

test("the two inject parts' calls that act and that the helper never uses are never names (stage 2 step 5 review)", () => {
  // Win32_UI_Input_KeyboardAndMouse and Win32_System_Shutdown, switched on in the installed build
  // from build step 5, hold these as well. The helper sends input, registers its stop key and locks
  // the PC. It never changes the owner's mouse or keyboard settings, and never signs the owner out,
  // shuts the PC down or restarts it.
  assert.deepEqual(INJECT_PARTS.slice(0, 2), ['windows/Win32_UI_Input_KeyboardAndMouse', 'windows/Win32_System_Shutdown']);
  assert.deepEqual(INPUT_ACTS, ['SwapMouseButton', 'SetDoubleClickTime', 'ActivateKeyboardLayout', 'LoadKeyboardLayoutA',
    'LoadKeyboardLayoutW', 'UnloadKeyboardLayout']);
  assert.deepEqual(SHUTDOWN_ACTS, ['ExitWindowsEx', 'InitiateShutdownA', 'InitiateShutdownW', 'InitiateSystemShutdownA',
    'InitiateSystemShutdownW', 'InitiateSystemShutdownExA', 'InitiateSystemShutdownExW']);
  for (const name of [...INPUT_ACTS, ...SHUTDOWN_ACTS]) assert.ok(NEVER_ADDED.includes(name), name);
  // The three calls the installed build is for stay real-only names, not never names.
  for (const name of REAL_ONLY) assert.ok(!NEVER_NAMES.includes(name), `${name} is what the installed build is for`);
  // A program that imports or holds one fails, whatever it is built for.
  for (const role of KINDS) {
    for (const name of INPUT_ACTS) {
      fails(judgeProgram(program(role, { imports: plus(BASE, 'USER32.dll', name) })), new RegExp(`\\bimports ${name}\\b.*never`));
      fails(judgeProgram(program(role, { texts: [...devTextsOf(role), name] })), new RegExp(`\\b${name}\\b.*as text`));
    }
    for (const name of SHUTDOWN_ACTS) {
      const dll = name === 'ExitWindowsEx' ? 'USER32.dll' : 'ADVAPI32.dll';
      fails(judgeProgram(program(role, { imports: plus(BASE, dll, name) })), new RegExp(`\\bimports ${name}\\b.*never`));
      fails(judgeProgram(program(role, { texts: [...devTextsOf(role), name] })), new RegExp(`\\b${name}\\b.*as text`));
    }
  }
  // The source names none, not even in a comment.
  for (const name of [...INPUT_ACTS, ...SHUTDOWN_ACTS]) {
    scanFails(scanCrate(crate({ 'src/app.rs': `// not ${name}\n` })), new RegExp(`src/app.rs.*\\b${name}\\b.*never`));
  }
});

test("the target check's reads of real windows are only in input/target.rs (proof 4 review)", () => {
  assert.equal(TARGET_FILE, 'src/input/target.rs');
  assert.deepEqual(TARGET_READS, ['OpenInputDesktop', 'GetUserObjectInformationW', 'CloseDesktop', 'OpenProcess', 'OpenProcessToken']);
  const reads = 'use windows::Win32::System::StationsAndDesktops::{CloseDesktop, GetUserObjectInformationW, OpenInputDesktop};\n'
    + 'use windows::Win32::System::Threading::{OpenProcess, OpenProcessToken};\n';
  scanPasses(scanCrate(crate({ 'src/input/target.rs': reads })));
  for (const name of TARGET_READS) {
    scanFails(scanCrate(crate({ 'src/app.rs': `fn x() { ${name}(); }\n` })), new RegExp(`src/app.rs.*\\b${name}\\b.*target.rs`));
    scanFails(scanCrate(crate({ 'src/input/target2.rs': `// ${name}\n` })), new RegExp(`src/input/target2.rs.*\\b${name}\\b`));
    scanFails(scanCrate(crate({ 'proofs/av-stub/src/main.rs': `fn main() { ${name}(); }\n` })), new RegExp(`proofs/av-stub.*\\b${name}\\b`));
  }
  // The real crate holds each in that file.
  const target = readCrate(CRATE).files.get(TARGET_FILE);
  for (const name of TARGET_READS) assert.match(target, new RegExp(`\\b${name}\\b`), name);
});

test("the token file may open the service's own token, and no other read of real windows (Part G)", () => {
  assert.deepEqual(TOKEN_READS, ['OpenProcessToken']);
  scanPasses(scanCrate(crate({ [TOKEN_FILE]: `${INJECT_CFG}use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};\n` })));
  for (const name of TARGET_READS.filter((read) => !TOKEN_READS.includes(read))) {
    scanFails(scanCrate(crate({ [TOKEN_FILE]: `${INJECT_CFG}// ${name}\n` })), new RegExp(`${esc(TOKEN_FILE)}.*\\b${name}\\b.*target.rs`));
  }
  // Only there: any other file under local/ is refused it, and says where it may be.
  for (const path of ['src/local/service.rs', REAL_STARTER_FILE, 'src/local/job.rs']) {
    scanFails(scanCrate(crate({ [path]: `${INJECT_CFG}// OpenProcessToken\n` })), new RegExp(`${esc(path)}.*OpenProcessToken.*${esc(TOKEN_FILE)}`));
  }
});

test("an attribute is read on the code: a bracket in a string or a comment neither ends nor starts one", () => {
  // The step's review, finding 11: a ] inside a string or a comment no longer ends an attribute early.
  const away = /src\/app\.rs:1 points a module at another file/;
  scanFails(scanCrate(crate({ 'src/app.rs': '#[cfg_attr(feature = "]", path = "../x.rs")]\nmod y;\n' })), away);
  scanFails(scanCrate(crate({ 'src/app.rs': '#[cfg_attr(feature = r#"]"#, path = "../x.rs")]\nmod y;\n' })), away);
  scanFails(scanCrate(crate({ 'src/app.rs': '#[cfg_attr(feature = "x" /* ] */, path = "../x.rs")]\nmod y;\n' })), away);
  scanFails(scanCrate(crate({ 'src/app.rs': '#[cfg_attr(feature = "x", // ]\n  path = "../x.rs")]\nmod y;\n' })), away);
  // Part H's case: a "#[" inside a string no longer starts one, so code after it is not read as one.
  scanPasses(scanCrate(crate({ 'src/app.rs': 'const A: &str = "#[";\nfn f() -> u8 { let path = 1; path }\n' })));
  scanPasses(scanCrate(crate({ 'src/app.rs': "const A: &str = r\"#![\";\nconst B: char = '[';\nfn f() -> u8 { let path = 1; path }\n" })));
  // The content is the raw text, strings and all: a path in a string is still seen.
  scanFails(scanCrate(crate({ 'src/app.rs': 'const A: &str = "#[";\n#[path = "../x.rs"]\nmod y;\n' })), /src\/app\.rs:2 points a module at another file/);
  // An attribute written in a comment is still read, as before: it only over-reports.
  scanFails(scanCrate(crate({ 'src/app.rs': '// #[path = "../x.rs"]\nfn f() {}\n' })), away);
});

test('no Windows call can be declared round the windows library', () => {
  const declarations = [
    'extern "system" {\n    fn SendInputX();\n}\n',
    'extern "C" { fn x(); }\n',
    'extern {\n}\n',
    'unsafe extern "system" { fn x(); }\n',
    'extern "C"\n{\n}\n',
    '#[link(name = "user32")]\nunsafe extern "system" {}\n',
    '#[link (name = "user32", kind = "raw-dylib")]\n',
    '#[cfg_attr(windows, link(name = "user32"))]\n',
    '#[link_name = "X"]\nfn x();\n',
    '#[link_ordinal(5)]\nfn x();\n',
    'windows::core::link!("user32.dll" "system" fn X() -> u32);\n',
    'link! { "user32.dll" "system" fn X() }\n',
    'use windows::core::link as declare;\n',
    'use windows::core::{PCWSTR, link};\n',
    'type F = unsafe extern "system" fn(x: u32) -> u32;\n',
    'let f: extern "C" fn() = g;\n',
    'core::arch::asm!("syscall");\n',
    'global_asm!("nop");\n',
    'naked_asm!("ret");\n',
    'include!("../../outside.rs");\n',
    '#[path = "../../outside.rs"]\nmod outside;\n',
    // Found at the review: each of these went past the first rules.
    'use core::arch::asm as run;\npub unsafe fn go(n: u32) { unsafe { run!("mov r10, rcx", "syscall", in("eax") n) } }\n',
    'use std::arch::x86_64::_rdtsc;\n',
    'use std::include as inc;\ninc!("../../outside.rs");\n',
    'use std::{include as inc};\n',
    'extern /* abi */ "system" { fn GetTickCount() -> u32; }\n',
    'macro_rules! d { ($a:literal) => { extern $a { fn GetTickCount() -> u32; } } }\nd!("system");\n',
    'use windows::core as wc;\nuse wc::link as declare;\ndeclare!("user32.dll" "system" fn InjectX(n: u32) -> i32);\n',
    'use windows_link::link;\n',
    'use windows_core::PCWSTR;\n',
    '#[unsafe(link_section = ".text")]\nstatic STUB: [u8; 3] = [0x0f, 0x05, 0xc3];\n',
    'let f: HOOKPROC = unsafe { core::mem::transmute(STUB.as_ptr()) };\n',
    'let f = unsafe { std::mem::transmute_copy::<usize, usize>(&1) };\n',
    'let g = unsafe { *(&p as *const *const u8 as *const unsafe fn()) };\n',
    'let h = p as *mut fn(u32);\n',
    'union Pun { p: *const u8, f: usize }\n',
  ];
  for (const text of declarations) scanFails(scanCrate(crate({ 'src/app.rs': text })), /src\/app.rs/);
  // A function written with a calling convention declares nothing; nor does reading a file as data,
  // a plain function type, or the word union in a sentence.
  scanPasses(scanCrate(crate({ 'src/app.rs': 'extern "system" fn hook_free(x: u32) -> u32 { x }\nconst V: &str = include_str!("x.json");\n'
    + 'struct T { edit: fn(String) -> String }\n// SAFETY: every form of the union is the same four bytes.\n' })));
});

test('the inject-only files hold no test, and no source holds a doc example', () => {
  for (const attribute of ['#[test]', '#[cfg(test)]', '#[cfg(all(test, feature = "inject"))]', '#[ test ]']) {
    for (const path of ['src/input/inject.rs', 'src/local/hotkey.rs', 'src/local/askwin.rs']) {
      scanFails(scanCrate(crate({ [path]: `${INJECT_CFG}${attribute}\nfn t() {}\n` })), new RegExp(`${path.replace(/\//g, '\\/')}.*test`));
    }
  }
  scanPasses(scanCrate(crate({ 'src/app.rs': '#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() {}\n}\n' })));
  const examples = ['/// ```\n/// x();\n/// ```\nfn x() {}\n', '//! ```rust\n//! x();\n//! ```\n', '/** ```\nx();\n``` */\nfn x() {}\n',
    '/// ~~~\n/// x();\n/// ~~~\n', '#[doc = include_str!("../README.md")]\nfn x() {}\n', '#![doc = "x"]\n',
    // rustdoc also builds a block indented by four spaces or a tab, and a block doc comment can hold one.
    '/// Example:\n///\n///     rigwake_screen::awake::x();\npub fn x() {}\n', '//!\tx();\n', '///  \tx();\nfn x() {}\n',
    '/** Sends it. */\nfn x() {}\n', '/*! The crate. */\n'];
  for (const text of examples) scanFails(scanCrate(crate({ 'src/app.rs': text })), /doc/);
  // A list item that wraps keeps fewer than four spaces.
  scanPasses(scanCrate(crate({ 'src/app.rs': '/// - an item that wraps\n///   onto a second line\nfn x() {}\n' })));
  // The inject-only files hold no doc comment at all: a block can be indented inside a list item.
  for (const text of ['/// Sends it.\npub fn send() {}\n', '//! The real sink.\n', '/// -     x();\npub fn send() {}\n']) {
    scanFails(scanCrate(crate({ 'src/input/inject.rs': `${INJECT_CFG}${text}` })), /src\/input\/inject.rs.*doc comment/);
  }
});

test('no folder or setting builds a test program or a program the fence does not read', () => {
  for (const name of ['tests', 'examples', 'benches', 'build.rs']) scanFails(scanCrate(crate({}, [name])), new RegExp(name));
  scanFails(scanCrate(crate({ 'src/bin/other.rs': 'fn main() {}\n' })), /src\/bin/);
  for (const section of ['[[test]]\nname = "t"\n', '[[bin]]\nname = "b"\n', '[[example]]\nname = "e"\n', '[[bench]]\nname = "b"\n']) {
    scanFails(scanCrate(crate({ 'Cargo.toml': `${TOML}\n${section}` })), /Cargo.toml.*target/);
  }
  const built = TOML.replace('name = "rigwake-screen"\n', 'name = "rigwake-screen"\nbuild = "make.rs"\n');
  scanFails(scanCrate(crate({ 'Cargo.toml': built })), /Cargo.toml.*build/);
  // Only the names the crate has today may be at its top level: cargo and rustup read others.
  for (const name of ['.cargo', 'core', 'rust-toolchain.toml', 'rust-toolchain', 'helpers']) {
    scanFails(scanCrate(crate({}, [name])), new RegExp(`${esc(name)} at its top level`));
  }
  scanPasses(scanCrate(crate({}, ['Cargo.lock', 'README.md', 'layout', 'out', 'target', 'proofs'])));
});

test('a cargo setting or toolchain file in the crate or any folder above it fails', () => {
  withFolder((root) => {
    const files = { 'Cargo.toml': TOML, 'src/lib.rs': LIB, 'src/main.rs': MAIN, 'res/version.rc': RC };
    writeCrate(join(root, 'wake', 'screen'), files);
    scanPasses(scanCrate(readCrate(join(root, 'wake', 'screen'))));
    for (const setting of ['.cargo/config.toml', '.cargo/config', 'rust-toolchain.toml', 'rust-toolchain']) {
      for (const where of ['', 'wake']) {
        const path = join(root, where, setting);
        writeCrate(root, { [join(where, setting)]: '[build]\nrustc-wrapper = "x"\n' });
        const scan = scanCrate(readCrate(join(root, 'wake', 'screen')));
        scanFails(scan, new RegExp(esc(setting.split('/').pop())));
        rmSync(path);
      }
    }
    // A proof's own cargo setting fails too.
    writeCrate(join(root, 'wake', 'screen'), { 'proofs/av-stub/.cargo/config.toml': '[build]\n' });
    scanFails(scanCrate(readCrate(join(root, 'wake', 'screen'))), /proofs\/av-stub\/.cargo\/config.toml/);
  });
});

test("a proof's own build output is not read, and nothing deeper is passed over", () => {
  withFolder((root) => {
    writeCrate(root, {
      'Cargo.toml': TOML, 'src/lib.rs': LIB, 'src/main.rs': MAIN, 'res/version.rc': RC,
      'proofs/av-stub/src/main.rs': 'fn main() {}\n',
      'proofs/av-stub/target/debug/x.rs': '#[test]\nfn t() {}\n',
      'proofs/av-stub/out/x.rs': '#[test]\nfn t() {}\n',
    });
    const read = readCrate(root);
    assert.ok(read.files.has('proofs/av-stub/src/main.rs'));
    assert.ok(![...read.files.keys()].some((path) => /^proofs\/av-stub\/(?:target|out)\//.test(path)), [...read.files.keys()].join(', '));
    scanPasses(scanCrate(read));
    // A module folder named out or target inside the proof's source is read.
    writeCrate(root, { 'proofs/av-stub/src/out/mod.rs': '#[test]\nfn t() {}\n' });
    scanFails(scanCrate(readCrate(root)), /proofs\/av-stub\/src\/out\/mod.rs.*test/);
  });
});

// ---- The first fence: the inject feature and its guards ------------------------------------

test('Cargo.toml has the inject feature as the design gives it, and no build has it by default', () => {
  scanPasses(scanCrate(crate({ 'Cargo.toml': TOML.replace(/\n {4}/g, ' ').replace(/,\n\]/, ' ]') })));
  const broken = [
    [TOML.replace(/# The real sink\.\ninject = \[[^\]]*\]\n/, ''), /inject/],
    [TOML.replace('    "windows/Win32_System_Shutdown",\n', ''), /inject/],
    [TOML.replace('"windows/Win32_System_Shutdown",', '"windows/Win32_System_Shutdown",\n    "windows/Win32_UI_Input_Pointer",'), /inject/],
    [TOML.replace('dev = []', 'dev = ["inject"]'), /dev/],
    [TOML.replace('dev = []', 'dev = []\ndefault = ["inject"]'), /default/],
    [TOML.replace('dev = []', 'dev = []\nmore = []'), /more/],
    [TOML.replace('"Win32_Foundation",', '"Win32_Foundation",\n    "Win32_UI_Input_KeyboardAndMouse",'), /Win32_UI_Input_KeyboardAndMouse/],
    [TOML.replace('"Win32_Foundation",', '"Win32_Foundation",\n    "Win32_System_Shutdown",'), /Win32_System_Shutdown/],
    [TOML.replace(FEATURES, ''), /features/],
    // Found at the review: each of these went past the first rules.
    [TOML.replace('"Win32_Foundation",', '"Win32_Foundation",\n    "Win32_UI_Input_\\u004beyboardAndMouse",'), /backslash/],
    [TOML.replace('dev = []', 'dev = []\n"default" = ["inject"]'), /default/],
    [TOML.replace('dev = []', "dev = []\n'default' = [\"inject\"]"), /default/],
    [`${TOML}\n[lib]\npath = "core/lib.rs"\n`, /\[lib\]/],
    [`lib.path = "core/lib.rs"\n${TOML}`, /before any table/],
    [`lib = { path = "core/lib.rs" }\n${TOML}`, /before any table/],
    [TOML.replace('serde_json = "1"', 'serde_json = "1"\nhelpers = { path = "helpers" }'), /path/],
    [TOML.replace('serde_json = "1"', 'serde_json = "1"\nhelpers = { "path" = "helpers" }'), /path/],
    [`${TOML}\n[workspace]\nmembers = ["."]\n`, /\[workspace\]/],
    [TOML.replace('name = "rigwake-screen"\n', 'name = "rigwake-screen"\nworkspace = "../.."\n'), /workspace/],
    [`${TOML}\n[patch.crates-io]\nwindows = { version = "0.101" }\n`, /\[patch.crates-io\]/],
    [`${TOML}\n[replace]\n`, /\[replace\]/],
    [`${TOML}\n[target.'cfg(windows)'.dependencies]\nwindows = { version = "0.101", features = ["Win32_UI_Accessibility"] }\n`, /table/],
    [`${TOML}\n[dependencies.windows]\nfeatures = ["Win32_System_Memory"]\n`, /\[dependencies.windows\]/],
    [`${TOML}\n[["bin"]]\nname = "other"\npath = "../elsewhere/main.rs"\n`, /target/],
    [`${TOML}\n[ "lib" ]\n`, /table/],
    [TOML.replace('"Win32_Foundation",', '"Win32_Foundation",\n    "Win32_UI_Accessibility",'), /Win32_UI_Accessibility/],
    [TOML.replace('"Win32_Foundation",', '"Win32_Foundation",\n    "Win32_System_Memory",'), /Win32_System_Memory/],
    [TOML.replace('"Win32_Foundation",', '"Win32_Foundation", "UI_Input_Preview_Injection",'), /UI_Input_Preview_Injection/],
    [TOML.replace('serde_json = "1"', 'serde_json = "1"\nother = "1"'), /other/],
    [TOML.replace('serde_json = "1"', 'serde_json = { version = "1", features = ["openssl"] }'), /openssl/],
    [TOML.replace('serde_json = "1"', 'serde_json = { git = "https://example.invalid/x" }'), /example/],
    [TOML.replace('name = "rigwake-screen"', 'name = """rigwake-screen\n"""'), /multi-line|string/],
  ];
  for (const [toml, pattern] of broken) scanFails(scanCrate(crate({ 'Cargo.toml': toml })), pattern);
  // The real Cargo.toml's parts are those the fence knows; one more is a reason until a review adds it.
  const real = readFileSync(CARGO_TOML, 'utf8');
  for (const part of WINDOWS_PARTS) assert.ok(real.includes(`"${part}"`), part);
  // Stage 1's 24, proof 4's Win32_System_StationsAndDesktops (which desktop takes input), and stage
  // 2's Win32_System_Time (the tray's time of a grant, in the PC's local time). Full access, build
  // step 2, Part E took Win32_System_Registry out with the start-up entry.
  assert.equal(WINDOWS_PARTS.length, 25);
  assert.ok(WINDOWS_PARTS.includes('Win32_System_StationsAndDesktops'));
  assert.ok(WINDOWS_PARTS.includes('Win32_System_Time'));
  for (const part of ['Win32_UI_Input_KeyboardAndMouse', 'Win32_System_Shutdown', 'Win32_UI_Accessibility', 'Win32_System_Memory']) {
    assert.ok(!WINDOWS_PARTS.includes(part), part);
  }
  assert.deepEqual(LIBRARIES, ['miniz_oxide', 'serde_json', 'str0m', 'windows']);
});

// ---- Full access, build step 2, Part E: the modes, 0.3.0, the menu ----------------------------

test('inject is exactly seven parts: the real sink\'s two, the system part\'s four and the ask window\'s cloak read', () => {
  // The security review of step 2 added Win32_Graphics_Dwm: the ask window reads whether a window
  // above it is cloaked (DwmGetWindowAttribute), in the installed build alone.
  const system = ['Win32_System_Services', 'Win32_System_JobObjects', 'Win32_System_Environment', 'Win32_Security_Authorization', 'Win32_Graphics_Dwm'];
  assert.deepEqual(INJECT_PARTS, ['windows/Win32_UI_Input_KeyboardAndMouse', 'windows/Win32_System_Shutdown', ...system.map((p) => `windows/${p}`)]);
  const real = readFileSync(CARGO_TOML, 'utf8');
  // With the real version file, which holds the real Cargo.toml's numbers.
  scanPasses(scanCrate(crate({ 'Cargo.toml': real, 'res/version.rc': readFileSync(join(CRATE, 'res', 'version.rc'), 'utf8') })));
  for (const part of system) {
    // Left out of inject, it fails; in every build, it fails.
    scanFails(scanCrate(crate({ 'Cargo.toml': TOML.replace(`    "windows/${part}",\n`, '') })), /inject feature must be exactly/);
    scanFails(scanCrate(crate({ 'Cargo.toml': TOML.replace('"Win32_Foundation",', `"Win32_Foundation",\n    "${part}",`) })),
      new RegExp(`switches on ${part} for every build`));
    assert.ok(!WINDOWS_PARTS.includes(part), part);
  }
  // An eighth fails too.
  scanFails(scanCrate(crate({ 'Cargo.toml': TOML.replace('"windows/Win32_Security_Authorization",', '"windows/Win32_Security_Authorization",\n    "windows/Win32_System_Memory",') })),
    /inject feature must be exactly/);
});

test('Win32_System_Registry is gone, and a registry name fails dev, installed and the source', () => {
  assert.ok(!WINDOWS_PARTS.includes('Win32_System_Registry'));
  assert.ok(!readFileSync(CARGO_TOML, 'utf8').includes('Registry'));
  scanFails(scanCrate(crate({ 'Cargo.toml': TOML.replace('"Win32_Foundation",', '"Win32_Foundation",\n    "Win32_System_Registry",') })),
    /Win32_System_Registry/);
  for (const role of ['dev', 'installed']) {
    for (const name of ['RegGetValueW', 'RegSetKeyValueW', 'RegDeleteKeyValueW', 'RegOpenKeyExW', 'RegEnumKeyExW', 'RegCloseKey']) {
      fails(judgeProgram(program(role, { imports: plus(BASE, 'ADVAPI32.dll', name) })), new RegExp(`imports ${name}\\b.*registry`));
    }
    for (const name of REGISTRY_CALLS) {
      fails(judgeProgram(program(role, { texts: [...devTextsOf(role), name] })), new RegExp(`${name} as text.*registry`));
      fails(judgeProgram(program(role, { wide: [name] })), new RegExp(`${name} as UTF-16 text.*registry`));
    }
    // RegisterHotKey, RegisterClassExW and RegisterWindowMessageW are no registry calls.
    passes(judgeProgram(program(role, { imports: plus(BASE, 'USER32.dll', 'RegisterClassExW', 'RegisterWindowMessageW') })));
  }
  for (const code of [
    'use windows::Win32::System::Registry::RegSetKeyValueW;\n',
    'fn f() { let _ = HKEY_CURRENT_USER; }\n',
    '// RegGetValueW reads the start-up entry.\n',
    'fn f() { let _ = "Registry"; }\n',
  ]) {
    scanFails(scanCrate(crate({ 'src/extra.rs': code })), /src\/extra\.rs:1 names .*registry/);
  }
  scanPasses(scanCrate(crate({ 'src/extra.rs': '// The registry is not read; RegisterClassExW makes a window class.\nfn f() {}\n' })));
});

test('res holds one file with one version block, Cargo.toml\'s numbers and nothing else', () => {
  assert.equal(RES_FILE, 'res/version.rc');
  scanPasses(scanCrate(crate({})));
  // The real version file, with the real Cargo.toml.
  const real = { 'Cargo.toml': readFileSync(CARGO_TOML, 'utf8'), 'res/version.rc': readFileSync(join(CRATE, 'res', 'version.rc'), 'utf8') };
  // The helper with the Timer is 0.7.0.
  assert.equal(packageVersion(real['Cargo.toml']), '0.7.0');
  assert.match(real['res/version.rc'], /VALUE "ProductVersion", "0\.7\.0"/);
  assert.match(real['res/version.rc'], /VALUE "FileVersion", "0\.7\.0"/);
  assert.match(real['res/version.rc'], /FILEVERSION 0,7,0,0\r?\nPRODUCTVERSION 0,7,0,0/);
  assert.match(readFileSync(CARGO_LOCK, 'utf8'), /\nname = "rigwake-screen"\r?\nversion = "0\.7\.0"\r?\n/);
  scanPasses(scanCrate(crate(real)));
  // Windows' line ends are the same file.
  scanPasses(scanCrate(crate({ 'res/version.rc': RC.replace(/\n/g, '\r\n') })));
  scanFails(scanCrate(crate({ 'res/version.rc': null })), /res\/version\.rc is missing/);
  const broken = [
    [{ 'res/version.rc': rc('0.3.0') }, /one version block with 0\.4\.0/],
    [{ 'Cargo.toml': TOML.replace('version = "0.4.0"', 'version = "0.4.1"') }, /one version block with 0\.4\.1/],
    [{ 'Cargo.toml': TOML.replace('version = "0.4.0"\n', '') }, /no \[package\] version/],
    [{ 'res/version.rc': RC.replace('"RigWake Screen"', '"Other"') }, /one version block/],
    [{ 'res/version.rc': RC.replace('      VALUE "ProductVersion"', '      VALUE "CompanyName", "x"\n      VALUE "ProductVersion"') }, /one version block/],
    [{ 'res/version.rc': `${RC}2 VERSIONINFO\n` }, /one version block/],
    [{ 'res/version.rc': `${RC}1 ICON "icon.ico"\n` }, /one version block/],
    [{ 'res/version.rc': `#include "other.rc"\n${RC}` }, /res\/version\.rc:1 has a #/],
    [{ 'res/version.rc': RC.replace('FILEOS 0x40004', 'FILEOS 0x40004 /* x */') }, /has a #, a backslash or a comment/],
    [{ 'res/version.rc': RC.replace('FILEOS 0x40004', 'FILEOS 0x40004 // x') }, /has a #, a backslash or a comment/],
    [{ 'res/version.rc': RC.replace('"RigWake Screen"', '"RigWake\\x20Screen"') }, /has a #, a backslash/],
    [{ 'res/version.rc': '' }, /one version block/],
    [{ 'res/other.rc': RC }, /res\/other\.rc: res\/ holds only res\/version\.rc/],
    [{ 'res/icon.ico': 'x' }, /res\/icon\.ico: res\/ holds only/],
  ];
  for (const [files, pattern] of broken) scanFails(scanCrate(crate(files)), pattern);
  // A folder in res/ fails, read from disk.
  withFolder((root) => {
    writeCrate(root, { 'Cargo.toml': TOML, 'src/lib.rs': LIB, 'src/main.rs': MAIN, 'res/version.rc': RC });
    scanPasses(scanCrate(readCrate(root)));
    mkdirSync(join(root, 'res', 'more'), { recursive: true });
    scanFails(scanCrate(readCrate(root)), /res\/more: res\/ holds no folder/);
  });
  // The words are the plan's: the numbers, the two names, nothing else.
  assert.deepEqual(versionWords('1.2.3').filter((w) => w.startsWith('"')),
    ['"StringFileInfo"', '"040904B0"', '"FileDescription"', '"RigWake Screen"', '"FileVersion"', '"1.2.3"', '"ProductName"',
      '"RigWake Screen"', '"ProductVersion"', '"1.2.3"', '"VarFileInfo"', '"Translation"']);
  assert.ok(versionWords('1.2.3').join(' ').includes('FILEVERSION 1 , 2 , 3 , 0 PRODUCTVERSION 1 , 2 , 3 , 0'));
});

test('lib.rs stops dev with inject, a test build and a doc example build with inject, before any item', () => {
  scanPasses(scanCrate(crate({ 'src/lib.rs': `${DOCTEST_GUARD}${TEST_GUARD}${DEV_GUARD}pub mod tray;\n` })));
  const broken = [
    LIB.replace(DEV_GUARD, ''),
    LIB.replace(TEST_GUARD, ''),
    LIB.replace(DOCTEST_GUARD, ''),
    LIB.replace(DOCTEST_GUARD, DOCTEST_GUARD.replace('doctest', 'doc')),
    LIB.replace(DOCTEST_GUARD, '').replace('pub mod video;\n', `pub mod video;\n${DOCTEST_GUARD}`),
    LIB.replace(TEST_GUARD, TEST_GUARD.replace('test', 'feature = "dev"')),
    LIB.replace(DEV_GUARD, DEV_GUARD.replace('compile_error!', 'println!')),
    LIB.replace(TEST_GUARD, '').replace('pub mod video;\n', `pub mod video;\n${TEST_GUARD}`),
    `pub mod first;\n${LIB}`,
    LIB.replace(TEST_GUARD, `mod inner {\n${TEST_GUARD}}\n`),
  ];
  for (const lib of broken) scanFails(scanCrate(crate({ 'src/lib.rs': lib })), /src\/lib.rs.*compile_error/);
});

test('main.rs stops a test build with inject at its top', () => {
  scanPasses(scanCrate(crate({ 'src/main.rs': `${TEST_GUARD}fn main() {}\n` })));
  const broken = [
    MAIN.replace(TEST_GUARD, ''),
    MAIN.replace(TEST_GUARD, '').replace('fn main() {}\n', `fn main() {}\n${TEST_GUARD}`),
    MAIN.replace(TEST_GUARD, DEV_GUARD),
    MAIN.replace(TEST_GUARD, `#[cfg(feature = "dev")]\nmod dev;\n${TEST_GUARD}`),
  ];
  for (const main of broken) scanFails(scanCrate(crate({ 'src/main.rs': main })), /src\/main.rs.*compile_error/);
});

test('the av-stub proof holds no test', () => {
  const stub = 'fn main() { unsafe { SendInput(&[], 40) }; }\n';
  scanPasses(scanCrate(crate({ 'proofs/av-stub/src/main.rs': stub, 'proofs/av-stub/Cargo.toml': '[package]\nname = "av-stub"\n' })));
  scanFails(scanCrate(crate({ 'proofs/av-stub/src/main.rs': `${stub}#[test]\nfn t() {}\n` })), /proofs\/av-stub.*test/);
  scanFails(scanCrate(crate({ 'proofs/av-stub/src/main.rs': `/// \`\`\`\n/// x();\n/// \`\`\`\n${stub}` })), /proofs\/av-stub.*doc/);
  scanFails(scanCrate(crate({ 'proofs/av-stub/src/main.rs': `/// Sends nothing.\n${stub}` })), /proofs\/av-stub.*doc comment/);
  scanFails(scanCrate(crate({ 'proofs/av-stub/tests/t.rs': 'fn t() {}\n' })), /proofs\/av-stub\/tests/);
  scanFails(scanCrate(crate({ 'proofs/av-stub/build.rs': 'fn main() {}\n' })), /proofs\/av-stub\/build.rs/);
});

// ---- The system proof's source ---------------------------------------------------------------

const PROOF_TOML = '[package]\nname = "rigwake-system-proof"\nversion = "0.1.0"\nedition = "2024"\npublish = false\n'
  + 'description = "Proof S: the system part\'s unknowns."\n\n[dependencies]\n# The helper\'s library, no feature.\n'
  + 'rigwake-screen = { path = "../.." }\nwindows = { version = "0.101", features = [\n'
  + PROOF_WINDOWS_PARTS.map((part) => `    "${part}",\n`).join('') + '] }\n';
/** win.rs: one short function for each Windows call, deciding nothing. */
const PROOF_WIN = '// One short function for each Windows call.\n'
  + 'use windows::Win32::System::Services::{RegisterServiceCtrlHandlerExW, SetServiceStatus, StartServiceCtrlDispatcherW};\n'
  + 'use windows::Win32::System::Threading::{CreateProcessAsUserW, OpenProcessToken};\n'
  + 'use windows::Win32::Security::{DuplicateTokenEx, SetTokenInformation};\n'
  + 'use windows::Win32::System::RemoteDesktop::WTSGetActiveConsoleSessionId;\n'
  + 'use windows::Win32::System::StationsAndDesktops::{CloseDesktop, GetUserObjectInformationW, OpenDesktopW, OpenInputDesktop, SetThreadDesktop};\n'
  + 'use windows::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey};\n'
  + 'extern "system" fn handler(control: u32, kind: u32, data: *mut c_void, context: *mut c_void) -> u32 { 0 }\n'
  + 'pub fn start(token: HANDLE) -> u32 { unsafe { CreateProcessAsUserW(Some(token), None, None, None, None, false, 0, None, None, &si, &mut pi) }; 0 }\n';
const PROOF_MAIN = '// Two modes: --service and --probe. Anything else ends it.\nmod lines;\nmod win;\n\n'
  + 'fn main() { let now = win::input_desktop_word(); }\n';
const PROOF_LINES = '// The log lines, plain text.\npub fn ready(ms: u64) -> String { format!("{{\\"step\\":\\"ready\\",\\"ms\\":{ms}}}") }\n';
const PROOF_FILES = {
  [`${PROOF_DIR}Cargo.toml`]: PROOF_TOML,
  [`${PROOF_DIR}src/main.rs`]: PROOF_MAIN,
  [`${PROOF_DIR}src/win.rs`]: PROOF_WIN,
  [`${PROOF_DIR}src/lines.rs`]: PROOF_LINES,
};
/** A made-up crate with the system proof's folder, its files changed or added by `files`. */
const proofCrate = (files = {}, top = []) => crate({ ...PROOF_FILES, ...files }, top);
/** The proof's files under their short names. */
const P = { toml: `${PROOF_DIR}Cargo.toml`, lock: `${PROOF_DIR}Cargo.lock`, main: `${PROOF_DIR}src/main.rs`, win: PROOF_WIN_FILE,
  lines: `${PROOF_DIR}src/lines.rs` };
const at = (path) => new RegExp(esc(path));

test("the system proof's source lists and paths are the plan's", () => {
  assert.equal(PROOF_DIR, 'proofs/system-proof/');
  assert.equal(PROOF_WIN_FILE, 'proofs/system-proof/src/win.rs');
  assert.deepEqual(PROOF_READS, ['OpenInputDesktop', 'GetUserObjectInformationW', 'CloseDesktop', 'OpenProcessToken']);
  for (const name of PROOF_READS) assert.ok(TARGET_READS.includes(name), name);
  // The target check's process read stays the target check's alone.
  assert.ok(!PROOF_READS.includes('OpenProcess'));
  assert.deepEqual(PROOF_TOP, ['Cargo.toml', 'Cargo.lock', 'src', 'target', 'out']);
  assert.deepEqual(PROOF_WINDOWS_PARTS, ['Win32_Foundation', 'Win32_Security', 'Win32_System_Services', 'Win32_System_Threading',
    'Win32_System_RemoteDesktop', 'Win32_System_StationsAndDesktops', 'Win32_UI_Input_KeyboardAndMouse', 'Win32_UI_WindowsAndMessaging']);
});

test("PROOF_WINDOWS_PARTS is exactly the parts the real proof's Cargo.toml lists", () => {
  const toml = readFileSync(join(CRATE, 'proofs', 'system-proof', 'Cargo.toml'), 'utf8');
  const parts = [...toml.replace(/#[^\n]*/g, '').matchAll(/"(Win32_\w+)"/g)].map((m) => m[1]);
  assert.deepEqual(parts, PROOF_WINDOWS_PARTS);
});

test('a made-up system proof folder passes the scan', () => {
  scanPasses(scanCrate(proofCrate()));
  // With the unbuilt av-stub beside it.
  scanPasses(scanCrate(proofCrate({ 'proofs/av-stub/src/main.rs': 'fn main() {}\n' })));
});

test('a system proof folder holding a copy of the real Cargo.lock passes, read from disk', () => {
  const lock = readFileSync(CARGO_LOCK, 'utf8');
  withFolder((root) => {
    writeCrate(root, { 'Cargo.toml': TOML, 'src/lib.rs': LIB, 'src/main.rs': MAIN, 'res/version.rc': RC, ...PROOF_FILES, [P.lock]: lock,
      // The proof's own build output is not read.
      [`${PROOF_DIR}target/release/x.rs`]: '#[test]\nfn t() { SendInput(); }\n', [`${PROOF_DIR}out/hashes.txt`]: 'SendInput\n' });
    const read = readCrate(root);
    assert.equal(read.files.get(P.lock), lock);
    assert.ok(![...read.files.keys()].some((path) => /^proofs\/system-proof\/(?:target|out)\//.test(path)));
    scanPasses(scanCrate(read));
  });
  // The name rules read the lock file: a never name or an input call in it fails.
  for (const name of ['keybd_event', 'SendInput', 'WriteProcessMemory', 'DuplicateTokenEx']) {
    scanFails(scanCrate(proofCrate({ [P.lock]: `${lock}\n# ${name}\n` })), new RegExp(`${esc(P.lock)}.*\\b${name}\\b`));
  }
});

test("Rust's syntax rules don't read the system proof's Cargo.toml and Cargo.lock; the name rules do", () => {
  const words = "an extern service, include!, core::arch, a union Parts { all }, #[link(name = 'x')] and /// docs";
  scanPasses(scanCrate(proofCrate({ [P.toml]: PROOF_TOML.replace('Proof S: the system part\'s unknowns.', words) })));
  scanPasses(scanCrate(proofCrate({ [P.lock]: `# ${words}\nversion = 4\n` })));
  // The same words in a Rust file of the proof fail.
  scanFails(scanCrate(proofCrate({ [P.lines]: `${PROOF_LINES}// ${words}\n` })), at(P.lines));
  for (const name of ['SetCursorPos', 'LockWorkStation', 'CreateServiceW', 'SetThreadDesktop', 'powershell']) {
    scanFails(scanCrate(proofCrate({ [P.toml]: PROOF_TOML.replace('Proof S', `Not ${name}`) })), new RegExp(`${esc(P.toml)}.*${name}`, 'i'));
  }
});

test("the system proof's own names live only in its win.rs", () => {
  for (const name of PROOF_ONLY) {
    for (const path of [P.main, P.lines, `${PROOF_DIR}src/win/inner.rs`, `${PROOF_DIR}src/Win2.rs`]) {
      scanFails(scanCrate(proofCrate({ [path]: `// ${name}\n` })), new RegExp(`${esc(path)}.*\\b${name}\\b`));
    }
  }
  // Under src/, in the layout probe and in the av-stub, all but RegisterHotKey, whose own rules stay.
  for (const name of PROOF_ONLY.filter((n) => n !== 'RegisterHotKey')) {
    scanFails(scanCrate(crate({ 'src/app.rs': `fn x() { ${name}(); }\n` })), new RegExp(`src/app.rs.*\\b${name}\\b`));
    scanFails(scanCrate(crate({ 'src/input/target.rs': `// ${name}\n` })), new RegExp(`src/input/target.rs.*\\b${name}\\b`));
    scanFails(scanCrate(crate({ 'src/local/hotkey.rs': `${INJECT_CFG}// ${name}\n` })), new RegExp(`src/local/hotkey.rs.*\\b${name}\\b`));
    scanFails(scanCrate(crate({ 'layout/nvenc_layout.c': `/* ${name} */\n` })), new RegExp(`layout/nvenc_layout.c.*\\b${name}\\b`));
    scanFails(scanCrate(crate({ 'proofs/av-stub/src/main.rs': `fn main() { ${name}(); }\n` })), new RegExp(`proofs/av-stub.*\\b${name}\\b`));
  }
  // The desktop moves are refused with the two files that may name them: the installed build's
  // desktop file, and the proof's win.rs.
  for (const name of ['OpenDesktopW', 'SetThreadDesktop']) {
    for (const path of ['src/app.rs', P.main]) {
      scanFails(scanCrate(proofCrate({ [path]: `// ${name}\n` })), new RegExp(`${esc(path)}.*${name}, which only ${esc(DESK_FILE)} may.*${esc(P.win)}`));
    }
  }
  // The calls of the never group stay never names in win.rs too.
  for (const name of DESKTOP_ACTS) {
    scanFails(scanCrate(proofCrate({ [P.win]: `${PROOF_WIN}// ${name}\n` })), new RegExp(`${esc(P.win)}.*\\b${name}\\b.*never`));
  }
});

test("the switch of a token's rights is named in no file, the proof's win.rs included", () => {
  for (const name of TOKEN_RIGHTS_NEVER) {
    for (const path of [P.win, P.main, P.lines, P.lock]) {
      scanFails(scanCrate(proofCrate({ [path]: `${path === P.win ? PROOF_WIN : ''}// ${name}\n` })), new RegExp(`${esc(path)}.*\\b${name}\\b.*switches a token's rights on`));
    }
    scanFails(scanCrate(proofCrate({ [P.toml]: PROOF_TOML.replace('Proof S', `Not ${name}`) })), new RegExp(`${esc(P.toml)}.*\\b${name}\\b`));
    for (const path of ['src/app.rs', 'src/input/target.rs', 'layout/nvenc_layout.c', 'proofs/av-stub/src/main.rs']) {
      scanFails(scanCrate(crate({ [path]: `// ${name}\n` })), new RegExp(`${esc(path)}.*\\b${name}\\b.*switches a token's rights on`));
    }
    scanFails(scanCrate(crate({ 'src/local/hotkey.rs': `${INJECT_CFG}// ${name}\n` })), new RegExp(`src/local/hotkey.rs.*\\b${name}\\b`));
  }
});

test('the system proof names neither SendInput nor LockWorkStation anywhere, nor RegisterHotKey outside win.rs', () => {
  for (const name of ['SendInput', 'LockWorkStation']) {
    for (const path of [P.win, P.main, P.lines]) scanFails(scanCrate(proofCrate({ [path]: `// ${name}\n` })), new RegExp(`${esc(path)}.*\\b${name}\\b`));
  }
  scanFails(scanCrate(proofCrate({ [P.main]: 'fn main() { RegisterHotKey(); }\n' })), new RegExp(`${esc(P.main)}.*RegisterHotKey`));
  // UnregisterHotKey is another name: outside win.rs its only reason is its own pin (finding 6).
  const other = scanCrate(proofCrate({ [P.main]: `${PROOF_MAIN}// UnregisterHotKey gives the keys back.\n` }));
  assert.equal(other.reasons.length, 1, other.reasons.join(' | '));
  assert.match(other.reasons[0], new RegExp(`^${esc(P.main)}:\\d+ names UnregisterHotKey, which only src/local/hotkey\\.rs may$`));
  scanPasses(scanCrate(proofCrate({ [P.win]: `${PROOF_WIN}// UnregisterHotKey gives the keys back.\n` })));
});

test("the system proof's win.rs starts a program only with CreateProcessAsUserW", () => {
  for (const text of ['use std::process::Command;\n', 'CreateProcessW(None, cmd);\n', 'CreateProcessAsUserA(t);\n', 'ShellExecuteW(None);\n',
    'WinExec(s!("x"), 0);\n', 'CreateProcessWithTokenW(t);\n', 'CreateProcessWithLogonW(u);\n']) {
    scanFails(scanCrate(proofCrate({ [P.win]: `${PROOF_WIN}${text}` })), new RegExp(`${esc(P.win)}.*starts another program`));
  }
  for (const path of [P.main, P.lines]) {
    scanFails(scanCrate(proofCrate({ [path]: '// CreateProcessAsUserW\n' })), new RegExp(`${esc(path)}.*CreateProcessAsUserW.*starts another program`));
  }
});

test("the system proof's win.rs reads the input desktop and its own token, and nothing more of the target check's", () => {
  for (const name of TARGET_READS.filter((n) => !PROOF_READS.includes(n))) {
    scanFails(scanCrate(proofCrate({ [P.win]: `${PROOF_WIN}// ${name}\n` })), new RegExp(`${esc(P.win)}.*\\b${name}\\b.*target.rs`));
  }
  for (const name of PROOF_READS) {
    scanFails(scanCrate(proofCrate({ [P.main]: `// ${name}\n` })), new RegExp(`${esc(P.main)}.*\\b${name}\\b`));
  }
});

test('the system proof names none of the new never names and has no window', () => {
  for (const name of [...SYSTEM_NEVER, ...PROOF_NO_WINDOW]) {
    for (const path of [P.win, P.main, P.toml]) {
      const text = path === P.toml ? PROOF_TOML.replace('Proof S', `Not ${name}`) : `// ${name}\n`;
      scanFails(scanCrate(proofCrate({ [path]: text })), new RegExp(`${esc(path)}.*\\b${name}\\b`));
    }
  }
});

test('the system proof holds no test, no doc comment and no other program', () => {
  for (const text of ['#[test]\nfn t() {}\n', '#[cfg(test)]\nmod tests {}\n', '/// Sends nothing.\nfn x() {}\n', '//! The proof.\n',
    '/** x */\nfn x() {}\n']) {
    for (const path of [P.main, P.win]) scanFails(scanCrate(proofCrate({ [path]: text })), new RegExp(`${esc(path)}.*(?:test|doc)`));
  }
  for (const path of ['tests/t.rs', 'examples/e.rs', 'benches/b.rs', 'build.rs', 'Build.rs', '.cargo/config.toml', 'rust-toolchain.toml',
    'README.md', 'src/bin/other.rs', 'src/Bin/other.rs']) {
    scanFails(scanCrate(proofCrate({ [`${PROOF_DIR}${path}`]: 'fn main() {}\n' })), at(`${PROOF_DIR}${path}`));
  }
});

test('under proofs/ only system-proof and the unbuilt av-stub may be', () => {
  for (const path of ['proofs/other/src/main.rs', 'proofs/system-proof2/src/main.rs', 'proofs/notes.md', 'proofs/av-stub2/Cargo.toml']) {
    scanFails(scanCrate(proofCrate({ [path]: 'fn main() {}\n' })), new RegExp(`${esc(path)}.*system-proof`));
  }
  withFolder((root) => {
    writeCrate(root, { 'Cargo.toml': TOML, 'src/lib.rs': LIB, 'src/main.rs': MAIN });
    mkdirSync(join(root, 'proofs', 'empty'), { recursive: true });
    scanFails(scanCrate(readCrate(root)), /proofs\/empty.*system-proof/);
  });
});

test("the system proof's Cargo.toml has only its package and the two libraries, as the plan gives them", () => {
  const deps = 'rigwake-screen = { path = "../.." }';
  const broken = [
    [`${PROOF_TOML}\n[features]\nx = []\n`, /\[features\]/],
    [`${PROOF_TOML}\n[[bin]]\nname = "b"\n`, /target/],
    [`${PROOF_TOML}\n[workspace]\n`, /\[workspace\]/],
    [`${PROOF_TOML}\n[patch.crates-io]\n`, /\[patch.crates-io\]/],
    [`${PROOF_TOML}\n[profile.release]\nlto = true\n`, /\[profile.release\]/],
    [`${PROOF_TOML}\n[build-dependencies]\ncc = "1"\n`, /\[build-dependencies\]/],
    [`${PROOF_TOML}\n[dependencies.windows]\nfeatures = ["Win32_System_Memory"]\n`, /\[dependencies.windows\]/],
    [`cargo-features = ["x"]\n${PROOF_TOML}`, /before any table/],
    [PROOF_TOML.replace(deps, `${deps}\nserde_json = "1"`), /serde_json/],
    [PROOF_TOML.replace(deps, 'rigwake-screen = { path = "../../.." }'), /rigwake-screen/],
    [PROOF_TOML.replace(deps, 'rigwake-screen = { path = "../..", features = ["inject"] }'), /rigwake-screen/],
    [PROOF_TOML.replace(deps, 'rigwake-screen = { path = "../..", features = ["dev"] }'), /rigwake-screen/],
    [PROOF_TOML.replace(deps, 'rigwake-screen = { path = "../..", default-features = false }'), /rigwake-screen/],
    [PROOF_TOML.replace(deps, 'rigwake-screen = { version = "0.2" }'), /rigwake-screen/],
    [PROOF_TOML.replace(deps, 'rigwake-screen = { path = "../..", package = "other" }'), /rigwake-screen/],
    [PROOF_TOML.replace(deps, 'helper = { package = "rigwake-screen", path = "../.." }'), /helper/],
    [PROOF_TOML.replace(deps, ''), /rigwake-screen/],
    [PROOF_TOML.replace(deps, `${deps}\n${deps}`), /rigwake-screen/],
    [PROOF_TOML.replace(deps, `${deps}\nwindows.version = "0.101"`), /windows.version/],
    [PROOF_TOML.replace('"Win32_Foundation",', '"Win32_Foundation",\n    "Win32_System_Memory",'), /Win32_System_Memory/],
    [PROOF_TOML.replace('"Win32_Foundation",', '"Win32_Foundation",\n    "Win32_UI_Shell",'), /Win32_UI_Shell/],
    [PROOF_TOML.replace('"Win32_Foundation",', '"Win32_Foundation",\n    "Win32_UI_Accessibility",'), /Win32_UI_Accessibility/],
    [PROOF_TOML.replace('version = "0.101", ', 'path = "../../elsewhere", '), /path/],
    [PROOF_TOML.replace('version = "0.101", ', 'git = "https://example.invalid/x", '), /git/],
    [PROOF_TOML.replace('version = "0.101", ', 'version = "*", '), /"\*"/],
    [PROOF_TOML.replace('publish = false', 'publish = false\nbuild = "make.rs"'), /build/],
    [PROOF_TOML.replace('publish = false', 'publish = false\nworkspace = "../.."'), /workspace/],
    [PROOF_TOML.replace('publish = false', 'publish = false\ndefault-run = "x"'), /default-run/],
    [PROOF_TOML.replace('name = "rigwake-system-proof"', 'name = "other-proof"'), /rigwake-system-proof/],
    [PROOF_TOML.replace('"Win32_Foundation",', '"Win32_\\u0046oundation",'), /backslash/],
    [PROOF_TOML.replace('description = "Proof S', 'description = """Proof S\n'), /multi-line|string/],
  ];
  for (const [toml, pattern] of broken) scanFails(scanCrate(proofCrate({ [P.toml]: toml })), new RegExp(`${esc(P.toml)}.*${pattern.source}|${pattern.source}.*${esc(P.toml)}`));
  // Its windows parts are on the proof's own list, which Part B fixes at the first compile.
  scanPasses(scanCrate(proofCrate({ [P.toml]: PROOF_TOML.replace('    "Win32_UI_WindowsAndMessaging",\n', '') })));
});

// ---- The system part: full access, build step 2, Part A -------------------------------------

/** The installed-only names, grouped by the one file under local/ each is pinned to. */
const installedFiles = () => {
  const byFile = {};
  for (const [name, { file }] of Object.entries(INSTALLED_ONLY)) (byFile[file] ??= []).push(name);
  return byFile;
};
/** BASE with these installed-only names (and the shared ones) imported, each from its own DLL. */
const installedImports = (names = INSTALLED_MUST) => names.reduce((imports, name) => plus(imports, mustDll(name), name), minus(BASE, ...INSTALLED_NO_LOCK));
/** A file's first line as an inject-only file needs it. */
const gateOf = (path) => (path.startsWith('src/local/') || path === 'src/input/inject.rs' ? INJECT_CFG : '');

test("the system part's lists are the plan's", () => {
  assert.deepEqual(installedFiles(), {
    'src/local/service.rs': ['StartServiceCtrlDispatcherW', 'RegisterServiceCtrlHandlerExW', 'SetServiceStatus'],
    'src/local/token.rs': ['DuplicateTokenEx', 'SetTokenInformation', 'WTSQueryUserToken', 'ConvertSidToStringSidW', 'WTSGetActiveConsoleSessionId'],
    'src/local/startas.rs': ['CreateProcessAsUserW', 'CreateEnvironmentBlock', 'DestroyEnvironmentBlock', 'InitializeProcThreadAttributeList',
      'UpdateProcThreadAttribute', 'DeleteProcThreadAttributeList'],
    'src/local/job.rs': ['CreateJobObjectW', 'SetInformationJobObject'],
    'src/local/folder.rs': ['GetSecurityInfo', 'ConvertSecurityDescriptorToStringSecurityDescriptorW'],
    'src/local/wake.rs': ['OpenEventW', 'ConvertStringSecurityDescriptorToSecurityDescriptorW'],
    'src/local/harden.rs': ['SetProcessMitigationPolicy', 'SetDefaultDllDirectories'],
    // Part J: the ask window's read of the windows above it, and nothing else done with them. The
    // security review of step 2 added the read of each one's cloak word.
    'src/local/askwin.rs': ['GetWindowRect', 'IsWindowVisible', 'DwmGetWindowAttribute'],
    // Step 3's Part A: the secure desktop opened by name, and a thread of the core's own moved.
    'src/local/desk.rs': ['OpenDesktopW', 'SetThreadDesktop'],
  });
  // GetWindow, its walk up the order, starts too many other names the programs keep as text
  // (GetWindowThreadProcessId, GetWindowsDirectoryW, GetWindowLongPtrW and more) to be looked for in
  // the bytes, so it is on no list.
  assert.ok(!INSTALLED_ONLY_NAMES.includes('GetWindow'));
  assert.deepEqual(INSTALLED_ONLY_NAMES, Object.keys(INSTALLED_ONLY));
  // The DLL of each, as the windows library 0.101.0 links it: userenv.dll is known.
  const dlls = Object.fromEntries(INSTALLED_ONLY_NAMES.map((name) => [name, INSTALLED_ONLY[name].dll]));
  assert.equal(dlls.CreateEnvironmentBlock, 'userenv.dll');
  assert.equal(dlls.DestroyEnvironmentBlock, 'userenv.dll');
  assert.equal(dlls.WTSQueryUserToken, 'wtsapi32.dll');
  for (const name of ['StartServiceCtrlDispatcherW', 'RegisterServiceCtrlHandlerExW', 'SetServiceStatus', 'CreateProcessAsUserW', 'DuplicateTokenEx',
    'SetTokenInformation', 'GetSecurityInfo', 'ConvertSecurityDescriptorToStringSecurityDescriptorW', 'ConvertStringSecurityDescriptorToSecurityDescriptorW',
    'ConvertSidToStringSidW']) {
    assert.equal(dlls[name], 'advapi32.dll', name);
  }
  for (const name of ['WTSGetActiveConsoleSessionId', 'InitializeProcThreadAttributeList', 'UpdateProcThreadAttribute', 'DeleteProcThreadAttributeList',
    'CreateJobObjectW', 'SetInformationJobObject', 'OpenEventW', 'SetProcessMitigationPolicy', 'SetDefaultDllDirectories']) {
    assert.equal(dlls[name], 'kernel32.dll', name);
  }
  for (const name of ['GetWindowRect', 'IsWindowVisible', 'OpenDesktopW', 'SetThreadDesktop']) assert.equal(dlls[name], 'user32.dll', name);
  assert.equal(dlls.DwmGetWindowAttribute, 'dwmapi.dll');
  // The proof's service, start and token names are the installed build's too, and from step 3 its desktop names.
  assert.deepEqual(PROOF_ONLY.filter((n) => INSTALLED_ONLY_NAMES.includes(n)), ['StartServiceCtrlDispatcherW', 'RegisterServiceCtrlHandlerExW',
    'SetServiceStatus', 'CreateProcessAsUserW', 'DuplicateTokenEx', 'SetTokenInformation', 'OpenDesktopW', 'SetThreadDesktop', 'WTSGetActiveConsoleSessionId']);
  for (const name of ['RegisterHotKey', ...TOKEN_RIGHTS_NEVER]) assert.ok(!INSTALLED_ONLY_NAMES.includes(name), name);
  // No installed-only name is on a list that refuses it.
  const refusing = [...NEVER_NAMES, ...REAL_ONLY, ...OWN_WINDOW_ONLY, ...SYSTEM_NEVER, ...TOKEN_RIGHTS_NEVER, ...PIPE_NEVER, ...PROOF_NEVER];
  for (const name of INSTALLED_ONLY_NAMES) assert.ok(!refusing.includes(name), name);
  // Stop 3: the seven names Rust's standard library imports from ntdll.
  assert.deepEqual(NTDLL_NAMES, ['NtCreateFile', 'NtCreateNamedPipeFile', 'NtOpenFile', 'NtReadFile', 'NtSetInformationFile', 'NtWriteFile',
    'RtlNtStatusToDosError']);
  for (const name of PROOF_NAMES['ntdll.dll']) assert.ok(NTDLL_NAMES.includes(name), name);
  // The access words: the two read-only ones anywhere, every other one of a token or a process only in the token file.
  assert.deepEqual(ACCESS_READS, ['TOKEN_QUERY', 'PROCESS_QUERY_LIMITED_INFORMATION']);
  assert.equal(ACCESS_WORDS.length, 40);
  assert.equal(new Set(ACCESS_WORDS).size, ACCESS_WORDS.length);
  for (const word of ACCESS_WORDS) assert.match(word, /^(?:TOKEN|PROCESS)_[A-Z0-9_]+$/);
  for (const word of ['TOKEN_DUPLICATE', 'TOKEN_ASSIGN_PRIMARY', 'TOKEN_ADJUST_SESSIONID', 'TOKEN_ADJUST_PRIVILEGES', 'TOKEN_ALL_ACCESS',
    'TOKEN_IMPERSONATE', 'PROCESS_ALL_ACCESS', 'PROCESS_VM_WRITE', 'PROCESS_CREATE_THREAD', 'PROCESS_DUP_HANDLE', 'PROCESS_TERMINATE']) {
    assert.ok(ACCESS_WORDS.includes(word), word);
  }
  for (const word of ACCESS_READS) assert.ok(!ACCESS_WORDS.includes(word), word);
  assert.equal(TOKEN_FILE, 'src/local/token.rs');
  assert.equal(REAL_STARTER_FILE, 'src/local/startas.rs');
  assert.equal(INSTALLED_ONLY.CreateProcessAsUserW.file, REAL_STARTER_FILE);
  assert.equal(WAKE_FILE, 'src/local/wake.rs');
  assert.equal(WAKE_EVENT, 'RigWakeScreenWake');
  assert.deepEqual(OPEN_FOLDER_FILES, ['src/start.rs', 'src/face.rs']);
  assert.deepEqual(STARTS, {
    explorer: 'Command::new(explorer).arg(folder).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()',
    own: 'Command::new(own).arg(part.word()).stdin(Stdio::from(ends.reads)).stdout(Stdio::from(ends.writes)).stderr(Stdio::null()).spawn()',
  });
});

test('a SYSTEM_NEVER name fails every kind of program, imported or kept as text', () => {
  for (const role of [...KINDS, 'probe', 'proof']) {
    const base = role === 'probe' ? PROBE_BASE : role === 'proof' ? PROOF_BASE : BASE;
    for (const name of SYSTEM_NEVER) {
      fails(judgeProgram(program(role, { imports: plus(base, 'KERNEL32.dll', name) })),
        new RegExp(`imports ${name} \\(from kernel32\\.dll\\): it is on the system part's never list`));
      fails(judgeProgram(program(role, { imports: base, texts: [...devTextsOf(role), `x${name}`] })), new RegExp(`holds ${name} as text.*never list`));
      fails(judgeProgram(program(role, { imports: base, wide: [name] })), new RegExp(`holds ${name} as UTF-16 text.*never list`));
    }
  }
});

test('each installed-only name must be in the installed program, and in no other kind', () => {
  passes(judgeProgram(program('installed', { imports: installedImports(), bare: true })));
  passes(judgeProgram({ ...program('installed', { imports: plus(installedImports(), 'USER32.dll', ...REAL_ONLY), bare: true }), realSink: true }));
  // Part J: "must hold". An installed program with none of them fails, and so does one without any one of them.
  fails(judgeProgram({ ...program('installed', { imports: plus(minus(BASE, ...INSTALLED_NO_LOCK), 'USER32.dll', ...REAL_ONLY), bare: true }), realSink: true }),
    /does not import StartServiceCtrlDispatcherW, which the installed build needs/);
  for (const name of INSTALLED_MUST) {
    const without = minus(installedImports(), name);
    fails(judgeProgram(program('installed', { imports: without, bare: true })), new RegExp(`does not import ${name}, which the installed build needs`));
    // Kept as text only: the readers disagree.
    fails(judgeProgram(program('installed', { imports: without, bare: true, texts: [name] })), new RegExp(`does not import ${name}.*readers disagree`));
  }
  for (const name of INSTALLED_ONLY_NAMES) {
    const { dll } = INSTALLED_ONLY[name];
    passes(judgeProgram(program('installed', { imports: plus(BASE, dll, name) })));
    // Text beside the import is the import's. A name still to come is refused as text alone (step 3's own test).
    passes(judgeProgram(program('installed', { imports: plus(BASE, dll, name), texts: [...devTextsOf('installed'), `x${name}`], wide: [name] })));
    // The standard library's own three may be in the development and test programs (the next test).
    for (const role of STD_START_NAMES.includes(name) ? ['probe'] : ['dev', 'test', 'probe']) {
      const base = role === 'probe' ? PROBE_BASE : BASE;
      fails(judgeProgram(program(role, { imports: plus(base, dll, name) })), new RegExp(`imports ${name} \\(from ${esc(dll)}\\): only the installed build may hold it`));
      fails(judgeProgram(program(role, { imports: base, texts: [...devTextsOf(role), `x${name}`] })), new RegExp(`holds ${name} as text.*only the installed build`));
      fails(judgeProgram(program(role, { imports: base, wide: [name] })), new RegExp(`holds ${name} as UTF-16 text.*only the installed build`));
    }
  }
  // The system proof holds its own names and none of the installed build's others.
  for (const name of INSTALLED_ONLY_NAMES.filter((n) => !PROOF_ONLY.includes(n))) {
    fails(judgeProgram(proofProgram({ imports: plus(PROOF_BASE, 'KERNEL32.dll', name) })), new RegExp(`imports ${name} \\(from kernel32\\.dll\\): only the installed build`));
    fails(judgeProgram(proofProgram({ texts: [`x${name}`] })), new RegExp(`holds ${name} as text.*only the installed build`));
  }
  passes(judgeProgram(proofProgram()));
});

test('SetEvent, which the wake and the stop thread share, must be in the installed program and in no other kind', () => {
  // Readings 2 and 12: the wake sets the core's event, and the stop thread is woken by its own.
  assert.deepEqual(INSTALLED_SHARED, { SetEvent: { files: ['src/local/wake.rs', 'src/local/hotkey.rs'], dll: 'kernel32.dll' } });
  assert.deepEqual(INSTALLED_MUST, [...INSTALLED_ONLY_NAMES, 'SetEvent']);
  for (const name of Object.keys(INSTALLED_SHARED)) assert.ok(!INSTALLED_ONLY_NAMES.includes(name), name);
  passes(judgeProgram(program('installed', { imports: installedImports(), bare: true })));
  fails(judgeProgram(program('installed', { imports: minus(installedImports(), 'SetEvent'), bare: true })), /does not import SetEvent, which the installed build needs/);
  fails(judgeProgram(program('installed', { imports: plus(minus(installedImports(), 'SetEvent'), 'other.dll', 'SetEvent'), bare: true })),
    /imports SetEvent from other\.dll: .*kernel32\.dll/);
  for (const role of ['dev', 'test', 'probe']) {
    const base = role === 'probe' ? PROBE_BASE : BASE;
    fails(judgeProgram(program(role, { imports: plus(base, 'KERNEL32.dll', 'SetEvent') })), /imports SetEvent \(from kernel32\.dll\): only the installed build may hold it/);
  }
  fails(judgeProgram(proofProgram({ imports: plus(PROOF_BASE, 'KERNEL32.dll', 'SetEvent') })), /imports SetEvent \(from kernel32\.dll\): only the installed build/);
  // The development and test programs hold it only inside longer names, the windows library's
  // methods ID3D11Fence::SetEventOnCompletion, IDXGIDevice2::EnqueueSetEvent and
  // IAudioEndpoint::SetEventHandle: those are other names.
  assert.deepEqual(LONGER_NAMES.SetEvent, ['SetEventOnCompletion', 'EnqueueSetEvent', 'SetEventHandle']);
  passes(judgeProgram(program('dev', { texts: [...DEV_TEXTS_BUILT, 'NtB6_11ID3D11Fence20SetEventOnCompletion', 'NtB6_12IDXGIDevice215EnqueueSetEvent'] })));
  passes(judgeProgram(program('test', { texts: ['NtB5_14IAudioEndpoint14SetEventHandle', 'SetEventOnCompletion', 'EnqueueSetEvent'] })));
  fails(judgeProgram(program('dev', { texts: [...DEV_TEXTS_BUILT, 'SetEventOnCompletion', 'xSetEvent'] })), /holds SetEvent as text.*only the installed build/);
  // In the source: in its two files under local/, behind inject, and in no other.
  scanPasses(scanCrate(crate({ 'src/local/wake.rs': `${INJECT_CFG}// SetEvent\n`, 'src/local/hotkey.rs': `${INJECT_CFG}// SetEvent\n` })));
  for (const path of ['src/app.rs', 'src/local/token.rs', 'src/local/askwin.rs', 'src/service.rs', TARGET_FILE]) {
    scanFails(scanCrate(crate({ [path]: `${gateOf(path)}// SetEvent\n` })), new RegExp(`${esc(path)}.*\\bSetEvent\\b.*src/local/wake\\.rs and src/local/hotkey\\.rs`));
  }
});

// ---- Step 2's security review, finding 6: both programs judged together ---------------------

/** Each file and the names of INSTALLED_EXTRA it may hold, in the table's order. */
const extraFiles = () => {
  const out = {};
  for (const [name, { files }] of Object.entries(INSTALLED_EXTRA)) for (const file of files) (out[file] ??= []).push(name);
  return out;
};
/** A development program's imports today, and an installed program's: its must names, the real sink's and the table's. */
const DEV_BOTH = plus(BASE, 'KERNEL32.dll', ...STD_START_NAMES);
const installedBoth = () => {
  const extra = Object.entries(INSTALLED_EXTRA).reduce((all, [name, { dll }]) => plus(all, dll, name), withInstalled(minus(DEV_BOTH, ...INSTALLED_NO_LOCK)));
  return plus(extra, 'USER32.dll', ...REAL_ONLY);
};
const both = (dev, installed) => judgeBoth({ devListing: listingOf(dev), installedListing: listingOf(installed) });

test("the installed program's other names are a table: each name with its files and its DLL, and none on another list", () => {
  const ASK_AND_QR = ['AdjustWindowRectExForDpi', 'BeginPaint', 'EndPaint', 'DrawTextW', 'GetDpiForWindow', 'GetSysColor', 'InvalidateRect',
    'LoadCursorW', 'SetWindowDisplayAffinity', 'SetWindowPos', 'ShowWindow', 'CreateFontIndirectW', 'DeleteObject', 'SelectObject', 'SetBkMode', 'SetTextColor'];
  const files = extraFiles();
  assert.deepEqual(Object.keys(files).sort(), ['src/input/inject.rs', 'src/local/askwin.rs', 'src/local/hotkey.rs', 'src/local/place.rs', 'src/local/qrwin.rs']);
  assert.deepEqual([...files['src/local/askwin.rs']].sort(), [...ASK_AND_QR, 'DrawFrameControl', 'GetWindow'].sort());
  assert.deepEqual([...files['src/local/qrwin.rs']].sort(), [...ASK_AND_QR, 'SetDIBitsToDevice'].sort());
  assert.deepEqual([...files['src/local/hotkey.rs']].sort(), ['MsgWaitForMultipleObjects', 'PeekMessageW', 'UnregisterHotKey']);
  assert.deepEqual([...files['src/input/inject.rs']].sort(), ['GetAncestor', 'GetAsyncKeyState', 'GetAwarenessFromDpiAwarenessContext', 'GetCursorPos',
    'GetDoubleClickTime', 'GetKeyboardLayout', 'GetMonitorInfoW', 'GetThreadDpiAwarenessContext', 'MapVirtualKeyExW', 'MonitorFromPoint', 'VkKeyScanExW',
    'WindowFromPoint']);
  assert.deepEqual(files['src/local/place.rs'], ['SHGetKnownFolderPath']);
  // The 35 of Part J's note, GetWindow among them: the ask window's walk up the order is pinned now.
  assert.equal(INSTALLED_EXTRA_NAMES.length, 35);
  assert.deepEqual(INSTALLED_EXTRA.GetWindow, { files: ['src/local/askwin.rs'], dll: 'user32.dll' });
  assert.deepEqual(INSTALLED_EXTRA_NAMES, Object.keys(INSTALLED_EXTRA));
  // The DLL each comes from, as the windows library 0.101.0 links it.
  const dll = (name) => INSTALLED_EXTRA[name].dll;
  for (const name of ['CreateFontIndirectW', 'DeleteObject', 'SelectObject', 'SetBkMode', 'SetTextColor', 'SetDIBitsToDevice']) assert.equal(dll(name), 'gdi32.dll', name);
  assert.equal(dll('SHGetKnownFolderPath'), 'shell32.dll');
  for (const name of INSTALLED_EXTRA_NAMES.filter((n) => !['gdi32.dll', 'shell32.dll'].includes(dll(n)))) assert.equal(dll(name), 'user32.dll', name);
  // No name of the table is on another list, and none is a never name.
  const others = [...INSTALLED_MUST, ...REAL_ONLY, ...NEVER_NAMES, ...SYSTEM_NEVER, ...PROOF_ONLY, ...OWN_WINDOW_ONLY, ...INSTALLED_NO_LOCK, ...STD_START_NAMES];
  for (const name of INSTALLED_EXTRA_NAMES) assert.ok(!others.includes(name), name);
  // The names whose part is not clear: none today, and each would carry its why.
  assert.deepEqual(INSTALLED_UNCLEAR, {});
});

test('both programs together: an installed-only name on no list fails, as does a table entry out of date', () => {
  passes(both(DEV_BOTH, installedBoth()));
  // A name the installed program imports and the development program does not, on no list.
  fails(both(DEV_BOTH, plus(installedBoth(), 'USER32.dll', 'SomeNewCall')), /imports SomeNewCall \(from user32\.dll\).*the development program does not.*on no list/);
  fails(both(DEV_BOTH, plus(installedBoth(), 'kernel32.dll', 'CreateMutexExW')), /imports CreateMutexExW.*on no list/);
  // The same name in both is not the installed build's own, and is judged by each program's own lists.
  passes(both(plus(DEV_BOTH, 'USER32.dll', 'GetFocus'), plus(installedBoth(), 'USER32.dll', 'GetFocus')));
  // The development program's own names the installed one lacks are not this check's.
  passes(both(plus(DEV_BOTH, 'USER32.dll', 'GetFocus'), installedBoth()));
  // Each table name must be the installed program's import, and not the development program's.
  fails(both(DEV_BOTH, minus(installedBoth(), 'GetWindow')), /INSTALLED_EXTRA lists GetWindow.*installed program does not import it/);
  fails(both(plus(DEV_BOTH, 'user32.dll', 'ShowWindow'), installedBoth()), /development program imports ShowWindow too.*take it off INSTALLED_EXTRA/);
  // From its own DLL only.
  fails(both(DEV_BOTH, plus(minus(installedBoth(), 'SHGetKnownFolderPath'), 'other.dll', 'SHGetKnownFolderPath')),
    /imports SHGetKnownFolderPath from other\.dll.*shell32\.dll/);
  // Case is the listing's: a DLL named in capitals is the same DLL.
  passes(both(DEV_BOTH, plus(minus(installedBoth(), 'GetCursorPos'), 'USER32.dll', 'GetCursorPos')));
  // A listing that can't be read fails, either one.
  fails(judgeBoth({ devListing: '', installedListing: listingOf(installedBoth()) }), /the development program: .*no listing/);
  fails(judgeBoth({ devListing: listingOf(DEV_BOTH), installedListing: 'nothing' }), /the installed program: /);
});

test('the command line judges both programs from one input, the two listings parted by one line', () => {
  const input = (dev, installed) => `${listingOf(dev)}\n${BOTH_SEPARATOR}\n${listingOf(installed)}`;
  assert.match(BOTH_SEPARATOR, /^#{4} rigwake-fence: the installed program #{4}$/);
  let out = run(['both'], input(DEV_BOTH, installedBoth()));
  assert.equal(out.status, 0, out.stdout + out.stderr);
  assert.match(out.stdout, /^fence: both programs: passed\. \d+ installed-only names, each on a list\.$/m);
  out = run(['both'], input(DEV_BOTH, plus(installedBoth(), 'USER32.dll', 'SomeNewCall')));
  assert.equal(out.status, 1, out.stdout + out.stderr);
  assert.match(out.stdout, /fence: both programs: FAILED\n {2}- .*SomeNewCall/);
  // No line between them, or two, fails closed.
  out = run(['both'], listingOf(DEV_BOTH));
  assert.equal(out.status, 1, out.stdout + out.stderr);
  assert.match(out.stdout, /FAILED[\s\S]*the input holds 0 parting lines, not 1/);
  out = run(['both'], `${input(DEV_BOTH, installedBoth())}\n${BOTH_SEPARATOR}\n`);
  assert.equal(out.status, 1, out.stdout + out.stderr);
  assert.match(out.stdout, /the input holds 2 parting lines, not 1/);
  // Arguments are refused: the input is all it reads.
  out = run(['both', '--file', CARGO_TOML], input(DEV_BOTH, installedBoth()));
  assert.equal(out.status, 1);
});

test('in the source each table name is in its own files only; the system proof keeps its stop keys\' two', () => {
  for (const [name, { files }] of Object.entries(INSTALLED_EXTRA)) {
    scanPasses(scanCrate(crate(Object.fromEntries(files.map((file) => [file, `${gateOf(file)}// ${name}\n`])))));
    for (const path of ['src/app.rs', 'src/local/token.rs', 'src/local/askwin.rs', 'src/input/inject.rs'].filter((p) => !files.includes(p))) {
      scanFails(scanCrate(crate({ [path]: `${gateOf(path)}// ${name}\n` })), new RegExp(`${esc(path)}.*\\b${name}\\b.*only ${esc(files.join(' and '))} may`));
    }
  }
  // GetWindow is matched as a word: the longer names are others.
  scanPasses(scanCrate(crate({ 'src/app.rs': '// GetWindowLongPtrW GetWindowThreadProcessId GetWindowTextW\n' })));
  // The real crate passes: the proof's win.rs names UnregisterHotKey and PeekMessageW for its own stop keys.
  const real = readCrate(CRATE);
  assert.match(real.files.get(PROOF_WIN_FILE), /\bUnregisterHotKey\b[\s\S]*\bPeekMessageW\b/);
  scanPasses(scanCrate(real));
});

test("the standard library's three start names may be in the development, test and installed programs, and are named only in startas.rs", () => {
  assert.deepEqual(STD_START_NAMES, ['InitializeProcThreadAttributeList', 'UpdateProcThreadAttribute', 'DeleteProcThreadAttributeList']);
  for (const name of STD_START_NAMES) assert.equal(INSTALLED_ONLY[name].file, REAL_STARTER_FILE, name);
  const std = plus(BASE, 'KERNEL32.dll', ...STD_START_NAMES);
  for (const role of KINDS) passes(judgeProgram(program(role, { imports: std })));
  passes(judgeProgram({ ...program('installed', { imports: plus(std, 'USER32.dll', ...REAL_ONLY) }), realSink: true }));
  // The probe and the system proof hold none of them today, so they still may not.
  fails(judgeProgram(program('probe', { imports: plus(PROBE_BASE, 'KERNEL32.dll', 'UpdateProcThreadAttribute') })), /only the installed build/);
  fails(judgeProgram(proofProgram({ imports: plus(PROOF_BASE, 'KERNEL32.dll', 'UpdateProcThreadAttribute') })), /only the installed build/);
  // The real start's other names stay refused in a development or test program.
  for (const role of ['dev', 'test']) {
    for (const [name, dll] of [['CreateProcessAsUserW', 'advapi32.dll'], ['CreateEnvironmentBlock', 'userenv.dll'], ['DestroyEnvironmentBlock', 'userenv.dll']]) {
      fails(judgeProgram(program(role, { imports: plus(std, dll, name) })), new RegExp(`imports ${name} \\(from ${esc(dll)}\\): only the installed build may hold it`));
    }
  }
  // In the source the three are text of the real starter only.
  for (const name of STD_START_NAMES) {
    for (const path of ['src/app.rs', STARTER_FILE, PIPE_FILE, TOKEN_FILE, 'src/local/service.rs', 'src/input/inject.rs']) {
      scanFails(scanCrate(crate({ [path]: `${gateOf(path)}// ${name}\n` })), new RegExp(`${esc(path)}.*\\b${name}\\b.*${esc(REAL_STARTER_FILE)}`));
    }
  }
});

test('an installed-only name from another DLL than its own fails the installed program; userenv.dll is known', () => {
  passes(judgeProgram(program('installed', { imports: plus(BASE, 'USERENV.dll', 'CreateEnvironmentBlock', 'DestroyEnvironmentBlock') })));
  for (const name of ['CreateEnvironmentBlock', 'DestroyEnvironmentBlock']) {
    for (const dll of ['kernel32.dll', 'userenv2.dll', 'advapi32.dll', 'api-ms-win-core-userenv-l1-1-0.dll']) {
      fails(judgeProgram(program('installed', { imports: plus(BASE, dll, name) })), new RegExp(`imports ${name} from ${esc(dll)}: .*userenv\\.dll`));
    }
  }
  for (const name of INSTALLED_ONLY_NAMES) {
    const { dll } = INSTALLED_ONLY[name];
    passes(judgeProgram(program('installed', { imports: plus(BASE, dll.toUpperCase().replace(/\.DLL$/, '.dll'), name) })));
    fails(judgeProgram(program('installed', { imports: plus(BASE, 'other.dll', name) })), new RegExp(`imports ${name} from other\\.dll: .*${esc(dll)}`));
  }
});

test('an ntdll name beyond the seven fails the development and the installed program', () => {
  for (const role of ['dev', 'installed']) {
    passes(judgeProgram(program(role, { imports: plus(BASE, 'ntdll.dll', ...NTDLL_NAMES) })));
    for (const name of ['NtQuerySystemInformation', 'NtOpenProcess', 'NtWriteVirtualMemory', 'NtCreateThreadEx', 'RtlAdjustPrivilege', 'LdrLoadDll',
      'NtDeviceIoControlFile']) {
      for (const dll of ['ntdll.dll', 'NTDLL.DLL', 'ntdll']) {
        fails(judgeProgram(program(role, { imports: plus(BASE, dll, name) })), new RegExp(`imports ${name} from ntdll(?:\\.dll)?: .*only the seven`));
      }
    }
  }
  // The rule is the two helpers': the system proof keeps its own two (PROOF_NAMES), and a test program is not judged by it.
  fails(judgeProgram(proofProgram({ imports: plus(PROOF_BASE, 'ntdll.dll', 'NtReadFile') })), /imports NtReadFile from ntdll\.dll: the system proof/);
  passes(judgeProgram(program('test', { imports: plus(BASE, 'ntdll.dll', 'NtQuerySystemInformation') })));
});

// ---- Full access, build step 3, Part A: the desktop moves -----------------------------------

const DESK_MOVES = ['OpenDesktopW', 'SetThreadDesktop'];

test('OpenDesktopW and SetThreadDesktop are for the installed program only, from user32, and fail dev, test and probe', () => {
  const real = plus(installedImports(), 'USER32.dll', ...REAL_ONLY);
  const installed = (imports, more = {}) => judgeProgram({ ...program('installed', { imports, ...more }), realSink: true });
  passes(installed(real));
  for (const name of DESK_MOVES) {
    assert.deepEqual(INSTALLED_ONLY[name], { file: DESK_FILE, dll: 'user32.dll' }, name);
    assert.ok(!NEVER_NAMES.includes(name), name);
    passes(installed(plus(minus(real, name), 'USER32.dll', name)));
    fails(installed(plus(minus(real, name), 'other.dll', name)), new RegExp(`imports ${name} from other\\.dll: .*user32\\.dll`));
    for (const role of ['dev', 'test', 'probe']) {
      const base = role === 'probe' ? PROBE_BASE : BASE;
      const why = 'only the installed build may hold it';
      fails(judgeProgram(program(role, { imports: plus(base, 'USER32.dll', name) })), new RegExp(`imports ${name} \\(from user32\\.dll\\): ${why}`));
      fails(judgeProgram(program(role, { imports: base, texts: [...devTextsOf(role), `x${name}`] })), new RegExp(`holds ${name} as text.*${why}`));
      fails(judgeProgram(program(role, { imports: base, wide: [name] })), new RegExp(`holds ${name} as UTF-16 text: ${why}`));
    }
  }
  passes(installed(plus(minus(real, ...DESK_MOVES), 'USER32.dll', ...DESK_MOVES)));
  // The system proof keeps both, as before: it must hold them.
  for (const name of DESK_MOVES) fails(judgeProgram(proofProgram({ imports: minus(PROOF_BASE, name) })), new RegExp(`does not import ${name}\\b`));
});

test('the installed program must hold both desktop moves', () => {
  // Part D brought SetThreadDesktop, with the input thread's move; Part F brought OpenDesktopW, with
  // the second stop thread. No name of the installed build's is still to come.
  const real = plus(installedImports(), 'USER32.dll', ...REAL_ONLY);
  passes(judgeProgram({ ...program('installed', { imports: real, bare: true }), realSink: true }));
  for (const name of DESK_MOVES) {
    assert.ok(INSTALLED_MUST.includes(name), name);
    fails(judgeProgram({ ...program('installed', { imports: minus(real, name), bare: true }), realSink: true }),
      new RegExp(`does not import ${name}, which the installed build needs \\(${esc(DESK_FILE)}\\)`));
  }
  passes(both(DEV_BOTH, installedBoth()));
});

test('in the source the desktop moves are only in local/desk.rs, behind inject', () => {
  assert.equal(DESK_FILE, 'src/local/desk.rs');
  const use = `use windows::Win32::System::StationsAndDesktops::{${[...DESK_MOVES, ...DESK_READS].join(', ')}};\n`;
  scanPasses(scanCrate(crate({ [DESK_FILE]: `${INJECT_CFG}${use}` })));
  scanFails(scanCrate(crate({ [DESK_FILE]: use })), /src\/local\/desk\.rs.*behind/);
  const others = [...Object.keys(installedFiles()).filter((file) => file !== DESK_FILE), HOTKEY_FILE, 'src/local/lock.rs', 'src/input/inject.rs',
    'src/input/thread.rs', 'src/video/worker.rs', 'src/desk.rs', 'src/app.rs', TARGET_FILE];
  for (const name of DESK_MOVES) {
    for (const path of others) {
      scanFails(scanCrate(crate({ [path]: `${gateOf(path)}// ${name}\n` })), new RegExp(`${esc(path)}.*\\b${name}\\b.*${esc(DESK_FILE)}`));
    }
  }
  // The other way to open a desktop by name, and the never group, are not for this file either.
  for (const name of [...DESKTOP_ACTS, 'SetWindowsHookExW', 'OpenWindowStationW']) {
    scanFails(scanCrate(crate({ [DESK_FILE]: `${INJECT_CFG}// ${name}\n` })), new RegExp(`${esc(DESK_FILE)}.*\\b${name}\\b.*never`));
  }
});

test("the desktop file may read the input desktop's name, open it and close it, and opens no program and no token", () => {
  assert.deepEqual(DESK_READS, ['OpenInputDesktop', 'GetUserObjectInformationW', 'CloseDesktop']);
  for (const name of DESK_READS) {
    scanPasses(scanCrate(crate({ [DESK_FILE]: `${INJECT_CFG}// ${name}\n` })));
    scanFails(scanCrate(crate({ [HOTKEY_FILE]: `${INJECT_CFG}// ${name}\n` })), new RegExp(`${esc(HOTKEY_FILE)}.*\\b${name}\\b.*target\\.rs.*${esc(DESK_FILE)}`));
  }
  for (const name of TARGET_READS.filter((read) => !DESK_READS.includes(read))) {
    scanFails(scanCrate(crate({ [DESK_FILE]: `${INJECT_CFG}// ${name}\n` })), new RegExp(`${esc(DESK_FILE)}.*\\b${name}\\b.*target\\.rs`));
  }
});

test("a desktop's access word beyond the read-only one is only in local/desk.rs", () => {
  assert.deepEqual(DESK_ACCESS_READS, ['DESKTOP_READOBJECTS']);
  assert.deepEqual(DESK_ACCESS_WORDS, ['DESKTOP_CREATEMENU', 'DESKTOP_CREATEWINDOW', 'DESKTOP_DELETE', 'DESKTOP_ENUMERATE', 'DESKTOP_HOOKCONTROL',
    'DESKTOP_JOURNALPLAYBACK', 'DESKTOP_JOURNALRECORD', 'DESKTOP_READ_CONTROL', 'DESKTOP_SWITCHDESKTOP', 'DESKTOP_SYNCHRONIZE', 'DESKTOP_WRITEOBJECTS',
    'DESKTOP_WRITE_DAC', 'DESKTOP_WRITE_OWNER', 'GENERIC_ALL', 'GENERIC_EXECUTE', 'GENERIC_READ', 'GENERIC_WRITE', 'MAXIMUM_ALLOWED']);
  // There it may be imported; what it is used for is pinned (DESK_PINS, the tests below).
  scanPasses(scanCrate(crate({ [DESK_FILE]: `${INJECT_CFG}use windows::Win32::Calls::{${DESK_ACCESS_WORDS.join(', ')}};\n` })));
  const others = ['src/app.rs', 'src/desk.rs', TARGET_FILE, 'src/input/thread.rs', 'src/video/worker.rs', TOKEN_FILE, HOTKEY_FILE, 'src/input/inject.rs'];
  for (const path of others) {
    for (const word of DESK_ACCESS_WORDS) {
      scanFails(scanCrate(crate({ [path]: `${gateOf(path)}fn x() -> u32 { ${word}.0 }\n` })), new RegExp(`${esc(path)}.*\\b${word}\\b.*${esc(DESK_FILE)}`));
      scanFails(scanCrate(crate({ [path]: `${gateOf(path)}// ${word}\n` })), new RegExp(`${esc(path)}.*\\b${word}\\b`));
    }
    // A mask made from a number is an access word too.
    for (const text of ['DESKTOP_ACCESS_FLAGS(1)', 'DESKTOP_ACCESS_FLAGS (0x0181)', 'DESKTOP_ACCESS_FLAGS(0 | 2)', 'DESKTOP_ACCESS_FLAGS(00002)', 'DESKTOP_ACCESS_FLAGS(all)']) {
      scanFails(scanCrate(crate({ [path]: `${gateOf(path)}fn x() { let a = ${text}; }\n` })), new RegExp(`${esc(path)}.*made from a number.*${esc(DESK_FILE)}`));
    }
    // No right at all, the read-only word and the mask's type by name may be anywhere.
    scanPasses(scanCrate(crate({ [path]: `${gateOf(path)}const A: DESKTOP_ACCESS_FLAGS = DESKTOP_ACCESS_FLAGS(0);\nconst B: DESKTOP_ACCESS_FLAGS = DESKTOP_READOBJECTS;\n` })));
  }
  // The system proof's win.rs keeps its own words.
  scanPasses(scanCrate(proofCrate({ [P.win]: `${PROOF_WIN}const A: DESKTOP_ACCESS_FLAGS = DESKTOP_ACCESS_FLAGS(GENERIC_ALL.0);\n` })));
});

/** A source file of the helper as it is today, and the made-up crate with that file changed. */
const ownFile = (path) => readCrate(CRATE).files.get(path);
const changed = (path, from, to) => {
  const text = ownFile(path);
  assert.equal(text.split(from).length, 2, `${path} holds once: ${from}`);
  return scanCrate(crate({ [path]: text.replace(from, () => to) }));
};

// Step 3's security review, S2 and note 25: the rights, the control flags, the inherit word and the
// name the desktop file opens a desktop with are pinned as written.
test("the desktop file's rights and its two open calls are exactly as pinned, and a wider one is refused", () => {
  assert.deepEqual(DESK_PINS[DESK_FILE].texts, [
    'const TO_STAND_ON: DESKTOP_ACCESS_FLAGS = DESKTOP_ACCESS_FLAGS( DESKTOP_READOBJECTS.0 | DESKTOP_WRITEOBJECTS.0 | DESKTOP_JOURNALPLAYBACK.0 | DESKTOP_HOOKCONTROL.0 | DESKTOP_JOURNALRECORD.0, );',
    'const TO_LISTEN_ON: DESKTOP_ACCESS_FLAGS = DESKTOP_READOBJECTS;',
    'OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, TO_STAND_ON)',
    'OpenDesktopW(w!("Winlogon"), DESKTOP_CONTROL_FLAGS(0), false, TO_LISTEN_ON.0)',
  ]);
  scanPasses(scanCrate(crate({ [DESK_FILE]: ownFile(DESK_FILE) })));
  const why = new RegExp(`${esc(DESK_FILE)}.*pin`);
  const listen = 'const TO_LISTEN_ON: DESKTOP_ACCESS_FLAGS = DESKTOP_READOBJECTS;';
  const stand = 'OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, TO_STAND_ON)';
  const secure = 'OpenDesktopW(w!("Winlogon"), DESKTOP_CONTROL_FLAGS(0), false, TO_LISTEN_ON.0)';
  for (const [from, to] of [
    // A wider right, by a word, by a number, and by another way to write the same.
    ['DESKTOP_JOURNALRECORD.0,\n);', 'DESKTOP_JOURNALRECORD.0 | GENERIC_ALL.0,\n);'],
    ['DESKTOP_JOURNALRECORD.0,\n);', 'DESKTOP_JOURNALRECORD.0 | 0x1ff,\n);'],
    ['DESKTOP_JOURNALRECORD.0,\n);', 'DESKTOP_JOURNALRECORD.0 | DESKTOP_SWITCHDESKTOP.0,\n);'],
    [listen, 'const TO_LISTEN_ON: DESKTOP_ACCESS_FLAGS = DESKTOP_WRITEOBJECTS;'],
    [listen, 'const TO_LISTEN_ON: DESKTOP_ACCESS_FLAGS = TO_STAND_ON;'],
    [listen, `${listen}\nconst MORE: DESKTOP_ACCESS_FLAGS = DESKTOP_ACCESS_FLAGS { 0: 0x1ff };`],
    [listen, `${listen}\nconst MORE: u32 = GENERIC_ALL.0;`],
    // Another flag, a handle passed on, another right, another desktop, in either call.
    [stand, 'OpenInputDesktop(DESKTOP_CONTROL_FLAGS(1), false, TO_STAND_ON)'],
    [stand, 'OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), true, TO_STAND_ON)'],
    [stand, 'OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, wider())'],
    [secure, 'OpenDesktopW(w!("Winlogon"), DESKTOP_CONTROL_FLAGS(0), false, TO_STAND_ON.0)'],
    [secure, 'OpenDesktopW(w!("Winlogon"), DESKTOP_CONTROL_FLAGS(0), false, 0x1ff)'],
    [secure, 'OpenDesktopW(w!("Winlogon"), DESKTOP_CONTROL_FLAGS(0), true, TO_LISTEN_ON.0)'],
    [secure, 'OpenDesktopW(w!("Winlogon"), DESKTOP_CONTROL_FLAGS(1), false, TO_LISTEN_ON.0)'],
    [secure, 'OpenDesktopW(w!("Other"), DESKTOP_CONTROL_FLAGS(0), false, TO_LISTEN_ON.0)'],
    [secure, 'OpenDesktopW(name, DESKTOP_CONTROL_FLAGS(0), false, TO_LISTEN_ON.0)'],
  ]) {
    scanFails(changed(DESK_FILE, from, to), why);
  }
  // A second call, also one written as the first; a call handed on; a name of its own in the import.
  for (const more of [`fn x() { unsafe { ${stand} }; }\n`, `fn x() { unsafe { ${secure} }; }\n`, 'fn x() { let open = OpenInputDesktop; }\n',
    'fn x() { const TO_STAND_ON: u32 = 0x1ff; }\n']) {
    scanFails(scanCrate(crate({ [DESK_FILE]: `${ownFile(DESK_FILE)}${more}` })), why);
  }
  scanFails(changed(DESK_FILE, 'OpenDesktopW, OpenInputDesktop,', 'OpenDesktopW as other, OpenInputDesktop,'), why);
  // The pinned text in a comment stands for nothing.
  scanFails(changed(DESK_FILE, secure, `OpenDesktopW(w!("Other"), DESKTOP_CONTROL_FLAGS(0), false, TO_LISTEN_ON.0) /* ${secure} */`), why);
});

// Step 3's security review, note 24: the watcher's and the target check's look, with no right at all.
test("the target check's open call and its right, none, are exactly as pinned, and a wider one is refused", () => {
  assert.deepEqual(DESK_PINS[TARGET_FILE].texts, [
    'pub const DESKTOP_ACCESS: DESKTOP_ACCESS_FLAGS = DESKTOP_ACCESS_FLAGS(0);',
    'OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_ACCESS)',
    'OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_READOBJECTS)',
  ]);
  scanPasses(scanCrate(crate({ [TARGET_FILE]: ownFile(TARGET_FILE) })));
  const why = new RegExp(`${esc(TARGET_FILE)}.*pin`);
  const none = 'pub const DESKTOP_ACCESS: DESKTOP_ACCESS_FLAGS = DESKTOP_ACCESS_FLAGS(0);';
  const open = 'OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_ACCESS)';
  for (const [from, to] of [
    [none, 'pub const DESKTOP_ACCESS: DESKTOP_ACCESS_FLAGS = DESKTOP_READOBJECTS;'],
    [none, 'pub const DESKTOP_ACCESS: DESKTOP_ACCESS_FLAGS = DESKTOP_ACCESS_FLAGS { 0: 0x1ff };'],
    [none, 'pub const DESKTOP_ACCESS: DESKTOP_ACCESS_FLAGS = wider();'],
    [open, 'OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_READOBJECTS)'],
    [open, 'OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, wider())'],
    [open, 'OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), true, DESKTOP_ACCESS)'],
    [open, 'OpenInputDesktop(DESKTOP_CONTROL_FLAGS(1), false, DESKTOP_ACCESS)'],
    ['HDESK, OpenInputDesktop, UOI_NAME', 'HDESK, OpenInputDesktop as look, UOI_NAME'],
  ]) {
    scanFails(changed(TARGET_FILE, from, to), why);
  }
});

test('the two hardening names stay in local/harden.rs alone', () => {
  // Step 3's Part H calls the same hardening from two more modes: it names neither call again.
  for (const name of ['SetProcessMitigationPolicy', 'SetDefaultDllDirectories']) {
    assert.deepEqual(INSTALLED_ONLY[name], { file: 'src/local/harden.rs', dll: 'kernel32.dll' }, name);
    assert.ok(INSTALLED_MUST.includes(name), name);
    for (const path of ['src/main.rs', 'src/mode.rs', 'src/pairmode.rs', 'src/app.rs', 'src/local/service.rs', DESK_FILE]) {
      const text = path === 'src/main.rs' ? `${MAIN}// ${name}\n` : `${gateOf(path)}// ${name}\n`;
      scanFails(scanCrate(crate({ [path]: text })), new RegExp(`${esc(path)}.*\\b${name}\\b.*src/local/harden\\.rs`));
    }
  }
});

test('a SYSTEM_NEVER name is refused in every file under src/, and in the probe and the av-stub', () => {
  const paths = ['src/app.rs', STARTER_FILE, PIPE_FILE, TARGET_FILE, 'src/service.rs', 'src/input/inject.rs', 'src/local/hotkey.rs',
    ...Object.keys(installedFiles())];
  for (const name of SYSTEM_NEVER) {
    for (const path of paths) {
      scanFails(scanCrate(crate({ [path]: `${gateOf(path)}// not ${name}\n` })), new RegExp(`${esc(path)}.*\\b${name}\\b.*system part's never list`));
      scanFails(scanCrate(crate({ [path]: `${gateOf(path)}fn x() { unsafe { ${name}(a) }; }\n` })), new RegExp(`${esc(path)}.*\\b${name}\\b.*never list`));
    }
    scanFails(scanCrate(crate({ 'layout/nvenc_layout.c': `/* ${name} */\n` })), new RegExp(`layout/nvenc_layout.c.*\\b${name}\\b.*never list`));
    scanFails(scanCrate(crate({ 'proofs/av-stub/src/main.rs': `fn main() { ${name}(); }\n` })), new RegExp(`proofs/av-stub.*\\b${name}\\b.*never list`));
  }
});

test('each installed-only name is named only in its one file under local/, behind inject', () => {
  const byFile = installedFiles();
  for (const [file, names] of Object.entries(byFile)) {
    scanPasses(scanCrate(crate({ [file]: `${INJECT_CFG}use windows::Win32::Calls::{${names.join(', ')}};\n` })));
  }
  scanPasses(scanCrate(crate(Object.fromEntries(Object.entries(byFile).map(([file, names]) => [file, `${INJECT_CFG}// ${names.join(', ')}\n`])))));
  for (const name of INSTALLED_ONLY_NAMES) {
    const own = INSTALLED_ONLY[name].file;
    const others = [...Object.keys(byFile), 'src/local/hotkey.rs', 'src/local/lock.rs', 'src/app.rs', 'src/service.rs',
      STARTER_FILE, 'src/input/inject.rs', TARGET_FILE].filter((file) => file !== own);
    for (const path of others) {
      scanFails(scanCrate(crate({ [path]: `${gateOf(path)}// ${name}\n` })), new RegExp(`${esc(path)}.*\\b${name}\\b.*${esc(own)}`));
    }
    for (const path of ['layout/nvenc_layout.c', 'proofs/av-stub/src/main.rs', P.main]) {
      scanFails(scanCrate(proofCrate({ [path]: `// ${name}\n` })), new RegExp(`${esc(path)}.*\\b${name}\\b`));
    }
    // In its own file, but not behind inject.
    scanFails(scanCrate(crate({ [own]: `use windows::Win32::Calls::${name};\n` })), new RegExp(`${esc(own)}.*behind`));
  }
  // The proof's win.rs keeps its own names.
  scanPasses(scanCrate(proofCrate()));
});

test('TokenLinkedToken and every access word beyond the two read-only ones are only in the token file', () => {
  const tokens = ACCESS_WORDS.filter((word) => word.startsWith('TOKEN_'));
  const processes = ACCESS_WORDS.filter((word) => word.startsWith('PROCESS_'));
  scanPasses(scanCrate(crate({ [TOKEN_FILE]: `${INJECT_CFG}use windows::Win32::Security::{TokenLinkedToken, ${tokens.join(', ')}};\n`
    + `use windows::Win32::System::Threading::{${processes.join(', ')}};\nconst M: TOKEN_ACCESS_MASK = TOKEN_ACCESS_MASK(8);\n`
    + 'const R: PROCESS_ACCESS_RIGHTS = PROCESS_ACCESS_RIGHTS(4096);\n' })));
  for (const word of ['TokenLinkedToken', ...ACCESS_WORDS]) {
    for (const path of ['src/app.rs', TARGET_FILE, REAL_STARTER_FILE, 'src/local/service.rs', 'src/local/hotkey.rs', 'src/session.rs']) {
      scanFails(scanCrate(crate({ [path]: `${gateOf(path)}fn x() -> u32 { ${word}.0 }\n` })), new RegExp(`${esc(path)}.*\\b${word}\\b.*${esc(TOKEN_FILE)}`));
      scanFails(scanCrate(crate({ [path]: `${gateOf(path)}// ${word}\n` })), new RegExp(`${esc(path)}.*\\b${word}\\b`));
    }
  }
  scanFails(scanCrate(proofCrate({ [P.main]: `${PROOF_MAIN}// TokenLinkedToken\n` })), new RegExp(`${esc(P.main)}.*TokenLinkedToken`));
  // A mask made from a number is an access word too.
  for (const text of ['TOKEN_ACCESS_MASK(2)', 'PROCESS_ACCESS_RIGHTS(0x10)', 'TOKEN_ACCESS_MASK (TOKEN_QUERY.0 | 2)']) {
    scanFails(scanCrate(crate({ [TARGET_FILE]: `fn x() { let a = ${text}; }\n` })), new RegExp(`${esc(TARGET_FILE)}.*made from a number.*${esc(TOKEN_FILE)}`));
  }
  // The two read-only words, and the two mask types by name, may be anywhere.
  scanPasses(scanCrate(crate({ [TARGET_FILE]: 'use windows::Win32::Security::{TOKEN_ACCESS_MASK, TOKEN_QUERY};\n'
    + 'const A: PROCESS_ACCESS_RIGHTS = PROCESS_QUERY_LIMITED_INFORMATION;\nfn f(a: TOKEN_ACCESS_MASK) -> TOKEN_ACCESS_MASK { a }\n' })));
  // The system proof's win.rs keeps its own words.
  scanPasses(scanCrate(proofCrate({ [P.win]: `${PROOF_WIN}const A: TOKEN_ACCESS_MASK = TOKEN_DUPLICATE;\n` })));
});

test('CreateProcessAsUserW is named only in the real starter, local/startas.rs, and in the proof\'s win.rs', () => {
  const real = `${INJECT_CFG}use windows::Win32::System::Threading::{CreateProcessAsUserW, InitializeProcThreadAttributeList, UpdateProcThreadAttribute,`
    + ' DeleteProcThreadAttributeList};\nuse windows::Win32::System::Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock};\n'
    + 'pub fn start(token: HANDLE) -> u32 { unsafe { CreateProcessAsUserW(Some(token), None, None, None, None, true, 0, None, None, &si, &mut pi) }; 0 }\n';
  scanPasses(scanCrate(crate({ [REAL_STARTER_FILE]: real })));
  for (const path of [STARTER_FILE, TOKEN_FILE, 'src/local/service.rs', 'src/app.rs', 'src/face.rs']) {
    scanFails(scanCrate(crate({ [path]: `${gateOf(path)}fn x() { CreateProcessAsUserW(t); }\n` })), new RegExp(`${esc(path)}.*CreateProcessAsUserW`));
  }
  // No other start in the real starter: no other CreateProcess call, no Command, no shell.
  for (const text of ['CreateProcessW(None, cmd);\n', 'CreateProcessAsUserA(t);\n', 'use std::process::Command;\n', 'ShellExecuteW(None);\n',
    'WinExec(s!("x"), 0);\n']) {
    scanFails(scanCrate(crate({ [REAL_STARTER_FILE]: `${real}${text}` })), new RegExp(`${esc(REAL_STARTER_FILE)}.*starts another program`));
  }
});

test('in the starter a renamed Command, a second own or explorer, or a changed argument list fails', () => {
  scanPasses(scanCrate(crate()));
  scanPasses(scanCrate(crate({ 'src/start.rs': START.replace('use std::process::{Child, Command, Stdio};', 'use std::process::Command;\nuse std::process::{Child, Stdio};') })));
  // Comments and strings that say the words are not code.
  scanPasses(scanCrate(crate({ 'src/start.rs': `${START}// The own program, and explorer, each started once.\nconst NOTE: &str = "own explorer";\n` })));
  const odd = [
    // Command renamed or held other than for its two starts.
    START.replace('{Child, Command, Stdio}', '{Child, Command as Run, Stdio}').replace('Command::new(own)', 'Run::new(own)'),
    START.replace('use std::process::{Child, Command, Stdio};', 'use std::process::{Child, Stdio};\nuse std::process::Command as Run;'),
    `${START}type Run = Command;\n`,
    `${START}fn maker() -> fn(&str) -> Command { Command::new }\n`,
    `${START}fn other(c: &mut Command) {}\n`,
    // A second own or explorer.
    START.replace('    Command::new(own)', '    let again = own.clone();\n    Command::new(own)'),
    START.replace('.stderr(Stdio::null()).spawn();', '.stderr(Stdio::null()).spawn();\n    drop(explorer);'),
    `${START}fn more(own: &Path) {}\n`,
    // Each start's arguments changed.
    START.replace('.arg(folder).stdin(', '.arg(folder).arg("/select").stdin('),
    START.replace('.arg(folder).stdin(', '.args([folder]).stdin('),
    // Explorer handed a standard handle, or one of them left as it is.
    START.replace('.arg(folder).stdin(Stdio::null())', '.arg(folder).stdin(Stdio::inherit())'),
    START.replace('.arg(folder).stdin(Stdio::null())', '.arg(folder)'),
    START.replace('.stdout(Stdio::null()).stderr(Stdio::null()).spawn();', '.stdout(Stdio::null()).spawn();'),
    START.replace('.stdout(Stdio::null()).stderr(Stdio::null()).spawn();', '.stderr(Stdio::null()).spawn();'),
    // Part D's Explorer start, which passed the face's handles on.
    START.replace('.arg(folder).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();', '.arg(folder).spawn();'),
    START.replace('.stderr(Stdio::null())', '.stderr(Stdio::inherit())'),
    START.replace('.stderr(Stdio::null())', '.stderr(Stdio::null()).env("X", "1")'),
    START.replace('.arg(part.word())', '.arg(part.word()).current_dir(folder)'),
    START.replace('Command::new(own).arg(part.word())', 'let mut c = Command::new(own); c.arg(part.word()); c'),
  ];
  for (const text of odd) {
    assert.notEqual(text, START);
    scanFails(scanCrate(crate({ 'src/start.rs': text })), /src\/start.rs.*(?:Command|own|explorer|argument)/);
  }
});

test('the word pipe in code outside pipe.rs is only the module\'s own path', () => {
  // As the crate uses it today: the module declared, imported and named by its path.
  scanPasses(scanCrate(crate({
    'src/lib.rs': `${LIB}pub mod pipe;\n`,
    'src/face.rs': 'use crate::pipe;\nfn f() { pipe::lines(x, |_| true); let _ = pipe :: write_line(&mut o, "a"); }\n',
    'src/app.rs': 'fn g() { let (core, part) = crate::pipe::pair()?; let crate::pipe::CoreEnds { reads, writes } = core; }\n',
    'src/start.rs': START.replace('use std::process::{Child, Command, Stdio};', 'use std::process::{Child, Command, Stdio};\nuse crate::pipe::PartEnds;'),
  })));
  // In comments, strings and longer words it is no code.
  scanPasses(scanCrate(crate({ 'src/app.rs': '// the face\'s pipe ends.\nconst S: &str = "a pipe";\nfn pipeline() {}\nstruct PipeReader;\nfn the_pipe_ends() {}\n' })));
  // A test module of its own is held to the rule too (step 2's Part B took its skip out).
  scanPasses(scanCrate(crate({ 'src/app.rs': 'fn x() {}\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() { let mut face = Reader::new(); face.read("{}"); }\n}\n' })));
  const odd = [
    'fn x() {}\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() { let mut pipe = Reader::new(); pipe.read("{}"); }\n}\n',
    'fn x() { let pipe = 1; }\n',
    'fn pipe() {}\n',
    'use std::io::*;\nfn f() { let make = pipe; }\n',
    'use std::io::*;\nfn f() { let make = pipe.clone(); }\n',
    'fn f() { let make = std::io::pipe; }\n',
    'use super::pipe;\n',
    'use crate::{pipe, parts};\n',
    'struct S { pipe: u8 }\n',
    'fn f(s: S) -> u8 { s.pipe }\n',
    'macro_rules! m { () => { pipe } }\n',
    // A test module that is not exactly #[cfg(test)] is code of the program.
    '#[cfg(any(test, feature = "dev"))]\nmod t {\n    fn f() { let pipe = 1; }\n}\n',
    'fn x() {}\n#[cfg(test)]\nmod tests {\n}\nfn y() { let pipe = 1; }\n',
  ];
  for (const text of odd) {
    for (const path of ['src/app.rs', 'src/face.rs', STARTER_FILE]) {
      const body = path === STARTER_FILE ? `${START}${text}` : text;
      scanFails(scanCrate(crate({ [path]: body })), new RegExp(`${esc(path)}.*pipe`));
    }
  }
  // pipe.rs itself is not judged by the word rule.
  scanPasses(scanCrate(crate({ [PIPE_FILE]: `${PIPE}fn f() { let pipe = io::pipe(); }\n` })));
});

test('open_folder is named only in start.rs and face.rs', () => {
  scanPasses(scanCrate(crate({ 'src/face.rs': 'fn open(f: &Path) { crate::start::open_folder(f); }\n' })));
  // Part I: the tray's window opens nothing; the face program opens the log folder itself.
  const paths = ['src/tray.rs', 'src/app.rs', 'src/session.rs', 'src/control.rs', 'src/local/hotkey.rs', 'src/local/startas.rs', 'src/input/inject.rs'];
  for (const path of paths) {
    scanFails(scanCrate(crate({ [path]: `${gateOf(path)}fn x() { crate::start::open_folder(f); }\n` })), new RegExp(`${esc(path)}.*open_folder`));
    scanFails(scanCrate(crate({ [path]: `${gateOf(path)}use crate::start::open_folder as show;\n` })), new RegExp(`${esc(path)}.*open_folder`));
  }
});

test("the wake event's name is only in local/wake.rs", () => {
  scanPasses(scanCrate(crate({ [WAKE_FILE]: `${INJECT_CFG}const NAME: PCWSTR = w!("Local\\\\${WAKE_EVENT}");\n` })));
  for (const path of ['src/app.rs', 'src/tray.rs', TOKEN_FILE, 'src/local/service.rs', 'src/stopkey.rs']) {
    scanFails(scanCrate(crate({ [path]: `${gateOf(path)}const NAME: &str = "Local\\\\${WAKE_EVENT}";\n` })), new RegExp(`${esc(path)}.*${WAKE_EVENT}.*${esc(WAKE_FILE)}`));
  }
});

test('the Rust code reader keeps code and blanks comments, strings and chars, line for line', () => {
  const code = 'let a = "pipe"; // pipe\n/* pipe\n */ let b = r#"pipe"#; let c = \'{\'; fn f<\'a>() {}\nlet d = pipe;';
  const out = rustCode(code);
  assert.equal(out.length, code.length);
  assert.deepEqual(out.split('\n').length, code.split('\n').length);
  assert.equal([...out.matchAll(/\bpipe\b/g)].length, 1);
  assert.match(out, /let d = pipe;$/);
  assert.match(out, /fn f<'a>\(\) \{\}/);
  assert.ok(!out.includes("'{'"));
});

test('a test command text is only ever a whole string of its own', () => {
  for (const text of TEST_COMMAND_TEXTS) {
    scanPasses(scanCrate(crate({ 'src/app.rs': `fn x(c: &str) -> bool { c == "${text}" }\n// Turn ${text} with care.\n` })));
    scanFails(scanCrate(crate({ 'src/app.rs': `const S: &str = "Type ${text} to go on.";\n` })), new RegExp(`src/app.rs.*"${text}"`));
    scanFails(scanCrate(crate({ 'src/app.rs': `const S: &str = "${text.toUpperCase()}";\n` })), new RegExp(`"${text}"`));
    scanFails(scanCrate(crate({ 'src/app.rs': `const S: &[u8] = br#"${text} now"#;\n` })), new RegExp(`"${text}"`));
  }
});

test('the scan fails closed on a crate it cannot read', () => {
  scanFails(scanCrate(crate({ 'src/lib.rs': null })), /src\/lib.rs/);
  scanFails(scanCrate(crate({ 'src/main.rs': null })), /src\/main.rs/);
  scanFails(scanCrate(crate({ 'Cargo.toml': null })), /Cargo.toml/);
  scanFails(scanCrate(readCrate(CRATE + 'no-such-folder')), /src/);
  for (const nothing of [null, undefined, {}]) scanFails(scanCrate(nothing), /nothing/);
});

test('the Rust string reader finds every kind of string and nothing else', () => {
  const code = [
    'let a = "x \\" y"; // "not this"',
    '/* "nor this" /* nested "no" */ still "no" */',
    'let b = r#"raw "quoted" text"#;',
    'let c = b"bytes"; let d = \'"\'; let e = \'\\\'\'; fn f<\'a>(x: &\'a str) {}',
    'let g = br##"two "# hashes"##; let h = c"cstr"; let i = \'x\'; let r#type = 1;',
    'let j = "multi',
    '  line"; let k = \'\\u{1F600}\'; let l = \'😀\'; let m = "after";',
  ].join('\n');
  assert.deepEqual(rustStrings(code).map(({ text, line }) => [text, line]), [
    ['x \\" y', 1], ['raw "quoted" text', 3], ['bytes', 4], ['two "# hashes', 5], ['cstr', 5], ['multi\n  line', 6], ['after', 7],
  ]);
});

test('the development texts the fence wants in the development program are those the source holds', () => {
  const strings = [...readCrate(CRATE).files].filter(([path]) => path.startsWith('src/')).flatMap(([, text]) => rustStrings(text).map((s) => s.text));
  for (const text of DEV_TEXTS) {
    const held = strings.some((s) => s.includes(text));
    if (DEV_TEXTS_BUILT.includes(text)) assert.ok(held, `the source holds "${text}"`);
    else assert.ok(!held, `the source now holds "${text}": add it to DEV_TEXTS_BUILT in wake/tools/screen-fence.mjs`);
  }
  // Stage 3, build step 2, Part I: `away on` and `code ok` are no commands any more: no string of
  // the source holds either, tests included.
  for (const gone of ['away on', GONE_STEP1_TEXT]) {
    assert.ok(!strings.some((s) => s.includes(gone)), `the source still holds "${gone}"`);
  }
});

// ---- Stage 3, build step 1, Part A: the link's new texts and files ----------------------------
// Plan: docs/superpowers/plans/2026-12-21-rigwake-screen-stage3-step1-link.md, "Part A" and "The
// fence: new names by list".

test("stage 3's new development texts fail an installed program, and the development one wants each only from the part that adds it", () => {
  for (const text of STAGE3_STEP1_TEXTS) {
    assert.ok(DEV_TEXTS.includes(text), text);
    for (const role of ['installed', 'proof']) {
      const base = role === 'proof' ? { imports: PROOF_BASE } : {};
      fails(judgeProgram(program(role, { ...base, texts: [`a line with ${text} in it`] })), new RegExp(`development text "${esc(text)}" as text`));
      fails(judgeProgram(program(role, { ...base, wide: [text] })), new RegExp(`development text "${esc(text)}" as UTF-16`));
    }
    // Not built yet: the development program passes without it, and with it.
    if (!DEV_TEXTS_BUILT.includes(text)) {
      passes(judgeProgram(program('dev')));
      passes(judgeProgram(program('dev', { texts: [...DEV_TEXTS_BUILT, text] })));
    } else {
      fails(judgeProgram(program('dev', { texts: DEV_TEXTS_BUILT.filter((t) => t !== text) })), new RegExp(`does not hold the development text "${esc(text)}"`));
    }
  }
  // The away path's switch stands in for the owner: whole strings only, as the other test commands.
  for (const text of ['away off']) {
    scanPasses(scanCrate(crate({ 'src/app.rs': `fn x(c: &str) -> bool { c == "${text}" }\n` })));
    scanFails(scanCrate(crate({ 'src/app.rs': `const S: &str = "Type ${text} now.";\n` })), new RegExp(`src/app.rs.*"${text}"`));
  }
  // `code ok` is no test command any more (Part E): no rule holds it, and a stand-in that names the
  // code's word is judged as any other line of the away path.
  scanPasses(scanCrate(crate({ 'src/app.rs': `const S: &str = "Type ${GONE_STEP1_TEXT} now.";\n` })));
  scanFails(
    scanCrate(crate({ 'src/app.rs': '#[cfg(feature = "dev")]\nfn away_code_ok(&mut self) { self.link.send(ToLink::CodeOk); }\n' })),
    /src\/app\.rs:\d+ is behind dev and names the away path/,
  );
});

test('the two files of the away path that touch Windows start behind dev or inject, and pass while they are not there', () => {
  assert.deepEqual(AWAY_FILES, ['src/link/forward.rs', 'src/signal/ask.rs']);
  // Stage 3, build step 2, Part C: the gate widened from dev alone (reading 3).
  assert.equal(AWAY_GATE, '#![cfg(any(feature="dev",feature="inject"))]');
  scanPasses(scanCrate(crate()));
  for (const path of AWAY_FILES) {
    for (const gate of ['#![cfg(any(feature="dev",feature="inject"))]', '#![cfg(any(feature = "dev", feature = "inject"))]', '  #! [ cfg ( any ( feature = "dev" , feature = "inject" ) ) ]']) {
      scanPasses(scanCrate(crate({ [path]: `// The away path.\n\n${gate}\n${siteOf(path)}fn f() {}\n` })));
    }
    const why = new RegExp(`${esc(path)} is not behind dev or inject`);
    scanFails(scanCrate(crate({ [path]: 'fn f() {}\n' })), why);
    // The gate must be the first line of code: not after an item, not in a comment, not another one.
    scanFails(scanCrate(crate({ [path]: 'use std::net::UdpSocket;\n#![cfg(any(feature="dev",feature="inject"))]\n' })), why);
    scanFails(scanCrate(crate({ [path]: '// #![cfg(any(feature="dev",feature="inject"))]\nfn f() {}\n' })), why);
    scanFails(scanCrate(crate({ [path]: '/* x */ #![cfg(any(feature="dev",feature="inject"))]\nfn f() {}\n' })), why);
    // The old gate, either feature alone, the other order, not, all, and an item's gate.
    for (const gate of ['#![cfg(feature="dev")]', '#![cfg(feature="inject")]', '#![cfg(any(feature="inject",feature="dev"))]',
      '#![cfg(not(feature="dev"))]', '#![cfg(all(feature="dev",feature="inject"))]', '#![cfg(any(feature="dev",feature="inject",test))]',
      '#[cfg(any(feature="dev",feature="inject"))]']) {
      scanFails(scanCrate(crate({ [path]: `${gate}\nfn f() {}\n` })), why);
    }
    // Its path is judged in any case, as Windows and cargo read it.
    scanFails(scanCrate(crate({ [path.replace('link', 'Link').replace('signal', 'Signal')]: 'fn f() {}\n' })), /is not behind dev or inject/);
  }
});

test('in the away path\'s files a dev line stands only on a stand-in', () => {
  assert.equal(AWAY_DEV_ONLY, 'in the away path\'s files a dev line stands only on the loopback rules, the fixed port, /dev-outside and the test commands');
  for (const path of ['src/app.rs', 'src/session.rs', 'src/store.rs', 'src/link/rtc.rs', 'src/link/policy.rs', 'src/link/outside.rs', 'src/link/addresses.rs']) {
    assert.ok(AWAY_DEV_FILES.includes(path), path);
  }
  for (const word of ['Loopback', 'Development', 'DEV_FORWARD_PORT', 'DEV_OUTSIDE', 'TestCommand', 'AwayOff', 'knock_bad', 'PhoneFar']) {
    assert.ok(AWAY_STAND_INS.includes(word), word);
  }
  const why = /src\/app\.rs:\d+ is behind dev and names the away path \(\w+\) with no stand-in/;
  const app = (body) => crate({ 'src/app.rs': body });
  // Behind dev, the away path's code fails: an item, a field, a statement, an arm, a block, both gates.
  for (const body of [
    '#[cfg(feature = "dev")]\nfn ask_outside(&mut self) {}\n',
    'struct E {\n    #[cfg(feature = "dev")]\n    kept: Kept,\n}\n',
    'fn f() {\n    #[cfg(feature = "dev")]\n    run.away.heard(1);\n}\n',
    'fn f() {\n    match a {\n        #[cfg(feature = "dev")]\n        Action::AskOutside { number } => self.ask(number),\n        _ => {}\n    }\n}\n',
    'fn f() {\n    #[cfg(feature = "dev")]\n    {\n        let x = 1;\n        run.away.outside = outside;\n    }\n}\n',
    '#[cfg(not(feature = "dev"))]\nfn forward_bind() {}\n',
    '#[cfg(feature="dev")]\n#[derive(Debug)]\nstruct AwayRun { door: u8 }\n',
    '#[cfg(feature = "dev")] use crate::link::policy::{HomeNet, Door};\n',
    '#[cfg(feature = "dev")]\nfn untick(&mut self) {}\n',
  ]) {
    scanFails(scanCrate(app(body)), why);
  }
  // On a stand-in it passes: the loopback rules, the fixed port, /dev-outside, the test commands.
  for (const body of [
    '#[cfg(feature = "dev")]\nAwayRules::Development => KnockFrom::Loopback,\n',
    '#[cfg(feature = "dev")]\nuse crate::link::policy::DEV_FORWARD_PORT;\n',
    'fn f() {\n    #[cfg(feature = "dev")]\n    let bind = SocketAddrV4::new(Ipv4Addr::LOCALHOST, DEV_FORWARD_PORT);\n}\n',
    '#[cfg(feature = "dev")]\nfn outside_base() -> Base { parse_base(ask::DEV_OUTSIDE) }\n',
    '#[cfg(feature = "dev")]\nStep::AwayOff => self.untick("menu"),\n',
    '#[cfg(feature = "dev")]\nfn knock_bad(&self) { self.forward.knock(); }\n',
    // Build step 2, Part I: the development build's own three, the end time now, the pass's 90 s
    // over and "Still there?" soon, as the session and the rules of away hear them.
    'fn f() {\n    match e {\n        #[cfg(feature = "dev")]\n        Event::AwayEnd => self.tell_away(away::Event::Off { by: away::By::EndTime }, now, &mut out),\n        _ => {}\n    }\n}\n',
    'fn f() {\n    match e {\n        #[cfg(feature = "dev")]\n        Event::PassLate => {\n            self.away.pass_late();\n        }\n        _ => {}\n    }\n}\n',
    'enum Event {\n    #[cfg(feature = "dev")]\n    StillSoon,\n}\nfn f() {\n    #[cfg(feature = "dev")]\n    if let Event::StillSoon = e { self.away.set_timing(away::Timing::SOON); }\n}\n',
  ]) {
    scanPasses(scanCrate(app(body)));
  }
  for (const word of ['AwayEnd', 'PassLate', 'StillSoon']) assert.ok(AWAY_STAND_INS.includes(word), word);
  // Without its stand-in's name the same line fails.
  scanFails(scanCrate(app('fn f() {\n    #[cfg(feature = "dev")]\n    self.away.pass_late();\n}\n')), why);
  // Behind any(dev, inject) it is in a program that runs: no rule. Nor a dev line that names no
  // word of the away path, a word in a comment or a string, the test module, or another file.
  for (const files of [
    { 'src/app.rs': '#[cfg(any(feature = "dev", feature = "inject"))]\nfn ask_outside(&mut self) {}\n' },
    { 'src/app.rs': '#[cfg(feature = "dev")]\nfn chaos(&mut self) { let x = 1; }\n' },
    { 'src/app.rs': '#[cfg(feature = "dev")]\n// the forward\nfn chaos(&mut self) { log("away"); }\n' },
    { 'src/app.rs': '// #[cfg(feature = "dev")]\nfn ask_outside() {}\n' },
    { 'src/app.rs': 'fn f() {}\n\n#[cfg(test)]\nmod tests {\n    #[cfg(feature = "dev")]\n    fn the_forward() {}\n}\n' },
    { 'src/control.rs': '#[cfg(feature = "dev")]\nfn forward() {}\n' },
  ]) {
    scanPasses(scanCrate(crate(files)));
  }
  // The item ends where it ends: a dev line before a plain one leaves the plain one alone.
  scanPasses(scanCrate(app('fn f() {\n    #[cfg(feature = "dev")]\n    let x = 1;\n    run.away.heard(1);\n}\n')));
  // Each file of the list is judged, and each hit is a reason.
  scanFails(scanCrate(crate({ 'src/link/rtc.rs': '#[cfg(feature = "dev")]\nfn forward_up() {}\n' })), /src\/link\/rtc\.rs:1 is behind dev/);
  const two = scanCrate(app('#[cfg(feature = "dev")]\nfn forward() {}\n#[cfg(feature = "dev")]\nfn outside() {}\n'));
  assert.equal(two.reasons.filter((reason) => why.test(reason)).length, 2);
});

test('the exclusive bind and its socket call are named only in link/forward.rs', () => {
  assert.equal(FORWARD_FILE, 'src/link/forward.rs');
  assert.deepEqual(FORWARD_PINS, ['SO_EXCLUSIVEADDRUSE', 'WSASocketW']);
  scanPasses(scanCrate(crate({ [FORWARD_FILE]: `${AWAY_GATE}\nuse windows::Win32::Networking::WinSock::{SO_EXCLUSIVEADDRUSE, WSASocketW};\n` })));
  const others = ['src/link/rtc.rs', 'src/link/mod.rs', 'src/signal/ask.rs', 'src/app.rs', 'src/local/harden.rs', 'src/link/forward/inner.rs',
    'proofs/system-proof/src/win.rs', 'proofs/av-stub/src/main.rs', 'layout/nvenc_layout.c'];
  for (const name of FORWARD_PINS) {
    for (const path of others) {
      const gate = path === 'src/signal/ask.rs' ? `${AWAY_GATE}\n` : gateOf(path);
      for (const body of [`// ${name}\n`, `const N: &str = "${name}";\n`, `fn x() { let _ = winsock::${name}; }\n`, `fn x() { let _ = x${name}y; }\n`]) {
        scanFails(scanCrate(crate({ [path]: `${gate}${body}` })), new RegExp(`${esc(path)}.*${name}.*${esc(FORWARD_FILE)}`));
      }
    }
  }
});

/** A gate file as Part B may write it: the forbid line, pure code, then its test module last. */
const GATE_OK = '// The gate: takes or drops one packet.\n#![forbid(unsafe_code)]\n\n'
  + 'pub fn take(packet: &[u8]) -> bool {\n    match packet.get(0) {\n        Some(&first) => first < 2,\n        None => false,\n    }\n}\n\n'
  + '#[cfg(test)]\nmod tests {\n    use super::*;\n    #[test]\n    fn empty_is_dropped() {\n        assert!(!take(&[]));\n        let v: Vec<u8> = vec![0];\n'
  + '        assert_eq!(take(&v.clone()), true);\n        let s = String::new();\n        let _ = format!("{s}").to_string().len();\n        Some(1).unwrap();\n    }\n}\n';

test("the gate's file forbids unsafe code and holds none of the words that panic or allocate, above its test module", () => {
  assert.equal(GATE_FILE, 'src/link/gate.rs');
  assert.equal(GATE_FORBID, '#![forbid(unsafe_code)]');
  assert.deepEqual(GATE_WORDS.map(([word]) => word), [
    'unsafe', 'unwrap', 'expect(', 'panic!', 'unreachable!', 'unimplemented!', 'todo!', 'assert', 'vec!', 'Vec<', 'Vec::', 'Box<', 'Box::',
    'String', 'format!', 'to_vec', '.clone()', 'to_owned', 'to_string', 'collect', 'Rc', 'HashMap',
  ]);
  scanPasses(scanCrate(crate({ [GATE_FILE]: GATE_OK })));
  scanPasses(scanCrate(crate({ [GATE_FILE]: GATE_OK.replace('#![forbid(unsafe_code)]', '#! [ forbid ( unsafe_code ) ]') })));
  // Absent until Part B makes it.
  scanPasses(scanCrate(crate()));
  // Without the forbid line, with it only in a comment, another level, or inside the test module.
  const noForbid = new RegExp(`${esc(GATE_FILE)}.*${esc(GATE_FORBID)}`);
  scanFails(scanCrate(crate({ [GATE_FILE]: GATE_OK.replace(GATE_FORBID, '') })), noForbid);
  scanFails(scanCrate(crate({ [GATE_FILE]: GATE_OK.replace(GATE_FORBID, `// ${GATE_FORBID}`) })), noForbid);
  scanFails(scanCrate(crate({ [GATE_FILE]: GATE_OK.replace(GATE_FORBID, '#![deny(unsafe_code)]') })), noForbid);
  scanFails(scanCrate(crate({ [GATE_FILE]: GATE_OK.replace(GATE_FORBID, '').replace('mod tests {', `mod tests {\n    ${GATE_FORBID}`) })), noForbid);
  // Each word above the test module fails, as text, comments included, with spaces inside it.
  const above = (line) => GATE_OK.replace('pub fn take', `${line}\npub fn take`);
  const cases = {
    unsafe: ['fn f() { unsafe { g() } }', '// no unsafe here', 'unsafe fn g() {}', 'const S: &str = "unsafe";'],
    unwrap: ['fn f(x: Option<u8>) -> u8 { x.unwrap() }', 'fn f(x: Option<u8>) -> u8 { x.unwrap_or(0) }'],
    'expect(': ['fn f(x: Option<u8>) -> u8 { x.expect("one") }', 'fn f(x: Option<u8>) -> u8 { x.expect ("one") }'],
    'panic!': ['fn f() { panic!("no") }', 'fn f() { panic !("no") }', 'fn f() { core::panic!() }'],
    'unreachable!': ['fn f() { unreachable!() }'],
    'unimplemented!': ['fn f() { unimplemented!() }'],
    'todo!': ['fn f() { todo!() }', 'fn f() { todo ! () }'],
    assert: ['fn f() { assert!(true) }', 'fn f() { debug_assert!(true) }', 'fn f() { assert_eq!(1, 1) }'],
    'vec!': ['fn f() { let _ = vec![1]; }', 'fn f() { let _ = vec ! [1]; }'],
    'Vec<': ['fn f(_: Vec<u8>) {}', 'fn f(_: Vec <u8>) {}'],
    'Vec::': ['fn f() { let _: () = Vec::new(); }', 'fn f() { let _ = Vec :: with_capacity(1); }'],
    'Box<': ['fn f(_: Box<u8>) {}'],
    'Box::': ['fn f() { let _ = Box::new(1); }'],
    String: ['fn f(_: String) {}', 'fn f(_: &dyn ToString) {}'],
    'format!': ['fn f() { let _ = format!("x"); }'],
    to_vec: ['fn f(p: &[u8]) { let _ = p.to_vec(); }'],
    '.clone()': ['fn f(p: &[u8; 4]) { let _ = p.clone(); }', 'fn f(p: &[u8; 4]) { let _ = p . clone ( ); }'],
    // The step's review, finding 10: more ways to allocate.
    to_owned: ['fn f(p: &[u8]) { let _ = p.to_owned(); }', '// no to_owned here'],
    to_string: ['fn f(x: u8) { let _ = x.to_string(); }'],
    collect: ['fn f(p: &[u8]) -> u32 { p.iter().map(|&b| u32::from(b)).collect() }'],
    Rc: ['use std::rc::Rc;', 'fn f(_: Rc<u8>) {}', 'fn f() { let _ = Rc :: new(1); }'],
    HashMap: ['fn f(_: &std::collections::HashMap<u8, u8>) {}'],
  };
  // Rc is a word of its own: a name that only holds the letters is not it.
  scanPasses(scanCrate(crate({ [GATE_FILE]: above('const SRC_PORT: u16 = 1;\nconst RCV: u16 = 2;') })));
  for (const [word, lines] of Object.entries(cases)) {
    for (const line of lines) {
      scanFails(scanCrate(crate({ [GATE_FILE]: above(line) })), new RegExp(`${esc(GATE_FILE)}:\\d+ .*"${esc(word)}"`));
    }
  }
});

test("the gate's test module is its last item, and the gate is one file", () => {
  const why = new RegExp(`${esc(GATE_FILE)}.*test module.*last`);
  // Code after the test module is not judged as above it, so it is refused.
  scanFails(scanCrate(crate({ [GATE_FILE]: `${GATE_OK}pub fn more() {}\n` })), why);
  // A #[cfg(test)] on another item than a module, first, is refused too.
  scanFails(scanCrate(crate({ [GATE_FILE]: GATE_OK.replace('#[cfg(test)]\nmod tests {', '#[cfg(test)]\nfn helper() {}\n#[cfg(test)]\nmod tests {') })), why);
  // A brace inside a string, a comment or a char of the test module does not end it.
  scanPasses(scanCrate(crate({ [GATE_FILE]: GATE_OK.replace('use super::*;', 'use super::*;\n    const B: &str = "}";\n    // }\n    const C: char = \'}\';') })));
  // A cfg(test) named only in a comment is no test module: all of the file is judged.
  scanFails(scanCrate(crate({ [GATE_FILE]: GATE_OK.replace('#[cfg(test)]', '// #[cfg(test)]') })), /gate\.rs:\d+ .*"assert"/);
  // A module of the gate's in a folder of its own would escape the reading: no such folder.
  for (const path of ['src/link/gate/inner.rs', 'src/link/Gate/inner.rs']) {
    scanFails(scanCrate(crate({ [GATE_FILE]: GATE_OK, [path]: 'pub fn f() {}\n' })), /src\/link\/gate\/.*one file/i);
  }
  const dirs = new Set(['src', 'src/link', 'src/link/gate']);
  scanFails(scanCrate({ ...crate({ [GATE_FILE]: GATE_OK }), dirs }), /src\/link\/gate.*one file/);
});

// ---- Stage 3, build step 2, Part A: the fence first ------------------------------------------
// Plan: docs/superpowers/plans/2026-12-21-rigwake-screen-stage3-step2-safety.md, "Part A" and "The
// fence: new names by list". A list that a later part fills wants nothing yet.

test("step 2's new development texts fail an installed program and the system proof, and the development one wants each only from the part that adds it", () => {
  assert.deepEqual(STAGE3_STEP2_TEXTS.filter((t) => TEST_COMMAND_TEXTS.includes(t)), ['away ask', 'ask day', 'ask week', 'ask open', 'ask done']);
  assert.deepEqual(STAGE3_STEP2_TEXTS.filter((t) => DEV_COMMAND_TEXTS.includes(t)), ['away end', 'pass late', 'still soon']);
  assert.deepEqual(STAGE3_STEP2_TEXTS.filter((t) => STAGE3_DEV_TEXTS.includes(t)), ['development away code']);
  for (const text of STAGE3_STEP2_TEXTS) {
    assert.ok(DEV_TEXTS.includes(text), text);
    for (const role of ['installed', 'proof']) {
      const base = role === 'proof' ? { imports: PROOF_BASE } : {};
      fails(judgeProgram(program(role, { ...base, texts: [...devTextsOf(role), `a line with ${text} in it`] })), new RegExp(`development text "${esc(text)}" as text`));
      fails(judgeProgram(program(role, { ...base, wide: [text] })), new RegExp(`development text "${esc(text)}" as UTF-16`));
    }
    if (!DEV_TEXTS_BUILT.includes(text)) {
      passes(judgeProgram(program('dev')));
      passes(judgeProgram(program('dev', { texts: [...DEV_TEXTS_BUILT, text] })));
    } else {
      fails(judgeProgram(program('dev', { texts: DEV_TEXTS_BUILT.filter((t) => t !== text) })), new RegExp(`does not hold the development text "${esc(text)}"`));
    }
  }
  // The five new stand-ins for the owner are whole strings only, as the other test commands.
  for (const text of ['away ask', 'ask day', 'ask week', 'ask open', 'ask done']) {
    scanPasses(scanCrate(crate({ 'src/app.rs': `fn x(c: &str) -> bool { c == "${text}" }\n` })));
    scanFails(scanCrate(crate({ 'src/app.rs': `const S: &str = "Type ${text} now.";\n` })), new RegExp(`src/app.rs.*"${text}"`));
  }
  // The development build's own three stand in for nothing the owner does: no whole string rule.
  for (const text of ['away end', 'pass late', 'still soon']) {
    scanPasses(scanCrate(crate({ 'src/app.rs': `const S: &str = "Type ${text} now.";\n` })));
  }
});

test("the installed program wants the away path's three words, each only from the part that builds it", () => {
  assert.deepEqual(INSTALLED_AWAY_TEXTS, ['away_code', 'lock_again', 'port_taken']);
  // Each joins INSTALLED_AWAY_TEXTS_BUILT, here and in the fence, with the part that puts it in the
  // installed build: Part C's widened gate brings `port_taken`, Part F's lock at the end `lock_again`,
  // and Part I, closing the lists, `away_code`, the line of a code tried (built since Part E). All
  // three are wanted now.
  assert.deepEqual(INSTALLED_AWAY_TEXTS_BUILT, ['away_code', 'lock_again', 'port_taken']);
  assert.deepEqual(INSTALLED_AWAY_TEXTS_BUILT, INSTALLED_AWAY_TEXTS);
  for (const text of INSTALLED_AWAY_TEXTS_BUILT) assert.ok(INSTALLED_AWAY_TEXTS.includes(text), text);
  // The unlock's words are held in every program here: the next test asks for them.
  const all = (texts, wide = []) => ({ ...program('installed', { texts: [...texts, ...INSTALLED_UNLOCK_TEXTS], wide }), awayTexts: INSTALLED_AWAY_TEXTS });
  passes(judgeProgram(all(INSTALLED_AWAY_TEXTS)));
  for (const text of INSTALLED_AWAY_TEXTS) {
    // The installed build's own words, so no development text.
    assert.ok(!DEV_TEXTS.some((dev) => dev.includes(text) || text.includes(dev)), text);
    // Wanted, as text or as UTF-16 text.
    const others = INSTALLED_AWAY_TEXTS.filter((t) => t !== text);
    fails(judgeProgram(all(others)), new RegExp(`does not hold the away path's word "${text}"`));
    passes(judgeProgram(all(others, [text])));
    // As the lists stand today.
    if (INSTALLED_AWAY_TEXTS_BUILT.includes(text)) {
      fails(judgeProgram(program('installed', { texts: INSTALLED_AWAY_TEXTS_BUILT.filter((t) => t !== text) })), new RegExp(`does not hold the away path's word "${text}"`));
      passes(judgeProgram(program('installed')));
    } else {
      passes(judgeProgram(program('installed')));
      passes(judgeProgram(program('installed', { texts: [...devTextsOf('installed'), text] })));
    }
  }
  // Only the installed program is asked for them.
  for (const role of ['dev', 'test']) passes(judgeProgram({ ...program(role), awayTexts: INSTALLED_AWAY_TEXTS }));
});

// The next two: docs/superpowers/plans/2026-12-22-rigwake-screen-unlock-and-end-lock.md, "H6".
test("the installed program wants the unlock's and the end lock's words, in either encoding", () => {
  assert.deepEqual(INSTALLED_UNLOCK_TEXTS, ['lock_open', 'end_lock']);
  for (const text of INSTALLED_UNLOCK_TEXTS) {
    // The installed build's own words, so no development text, and none of the away path's.
    assert.ok(!DEV_TEXTS.some((dev) => dev.includes(text) || text.includes(dev)), text);
    assert.ok(!INSTALLED_AWAY_TEXTS.includes(text), text);
    const others = devTextsOf('installed').filter((t) => t !== text);
    fails(judgeProgram(program('installed', { texts: others })), new RegExp(`does not hold the unlock's word "${text}"`));
    passes(judgeProgram(program('installed', { texts: others, wide: [text] })));
  }
  passes(judgeProgram(program('installed')));
  // No other kind of program is asked for them.
  for (const role of ['dev', 'test']) passes(judgeProgram(program(role)));
  passes(judgeProgram(proofProgram()));
});

test("the Timer's test command stays out of the installed program and the system proof, and the development one holds it", () => {
  assert.ok(TEST_COMMAND_TEXTS.includes(TIMER_DEV_TEXT));
  assert.ok(DEV_TEXTS.includes(TIMER_DEV_TEXT) && DEV_TEXTS_BUILT.includes(TIMER_DEV_TEXT));
  for (const role of ['installed', 'proof']) {
    const base = role === 'proof' ? { imports: PROOF_BASE } : {};
    fails(judgeProgram(program(role, { ...base, texts: [...devTextsOf(role), `a line with ${TIMER_DEV_TEXT} in it`] })), /development text "timer clear" as text/);
    fails(judgeProgram(program(role, { ...base, wide: [TIMER_DEV_TEXT] })), /development text "timer clear" as UTF-16/);
  }
  fails(judgeProgram(program('dev', { texts: DEV_TEXTS_BUILT.filter((t) => t !== TIMER_DEV_TEXT) })), /does not hold the development text "timer clear"/);
});

test('the unlock plan\'s test commands stay out of the installed program and the system proof, and the development one holds each', () => {
  assert.deepEqual(UNLOCK_DEV_TEXTS.filter((t) => TEST_COMMAND_TEXTS.includes(t)), ['endlock ask', 'endlock on']);
  assert.deepEqual(UNLOCK_DEV_TEXTS.filter((t) => DEV_COMMAND_TEXTS.includes(t)), ['lock opens ctrl', 'lock opens space', 'lock opens none']);
  for (const text of UNLOCK_DEV_TEXTS) {
    assert.ok(DEV_TEXTS.includes(text) && DEV_TEXTS_BUILT.includes(text), text);
    for (const role of ['installed', 'proof']) {
      const base = role === 'proof' ? { imports: PROOF_BASE } : {};
      fails(judgeProgram(program(role, { ...base, texts: [...devTextsOf(role), `a line with ${text} in it`] })), new RegExp(`development text "${esc(text)}" as text`));
      fails(judgeProgram(program(role, { ...base, wide: [text] })), new RegExp(`development text "${esc(text)}" as UTF-16`));
    }
    fails(judgeProgram(program('dev', { texts: DEV_TEXTS_BUILT.filter((t) => t !== text) })), new RegExp(`does not hold the development text "${esc(text)}"`));
  }
  // `endlock on` holds `lock on` inside it. It does not count as that command where the development
  // program must hold it, and it is no way round the rule that the installed one must not.
  const without = DEV_TEXTS_BUILT.filter((t) => t !== 'lock on');
  assert.ok(without.includes('endlock on'));
  fails(judgeProgram(program('dev', { texts: without })), /does not hold the development text "lock on"/);
  passes(judgeProgram(program('dev', { texts: without, wide: ['lock on'] })));
  fails(judgeProgram(program('installed', { texts: [...devTextsOf('installed'), 'endlock on'] })), /holds the development text "lock on" as text/);
  // Nothing unticks the lock at the end but the ask's yes: no command says off.
  assert.ok(!DEV_TEXTS.some((text) => text.startsWith('endlock') && text !== 'endlock ask' && text !== 'endlock on'));
});

test("the away code's file is named only in store.rs, the site's host in no file, and its file and its stand-in only in signal/ask.rs", () => {
  // Part C adds the code file's entropy text, store.rs's alone too.
  assert.deepEqual(AWAY_TEXT_PINS, { 'screen-awaycode.bin': 'src/store.rs', 'rigwake-screen away code v1': 'src/store.rs' });
  scanPasses(scanCrate(crate({ 'src/store.rs': 'pub const AWAY_CODE_ENTROPY: &[u8] = b"rigwake-screen away code v1";\n' })));
  scanFails(scanCrate(crate({ 'src/crypto.rs': 'const E: &[u8] = b"rigwake-screen away code v1";\n' })), /src\/crypto\.rs:1 names rigwake-screen away code v1, which only src\/store\.rs may/);
  // The open source plan's step 2: the host is written in no file. The build reads it from the one
  // file beside the crate, which signal/ask.rs alone names, with the stand-in for every other build.
  assert.equal(SITE_FILE, 'src/signal/ask.rs');
  assert.equal(SITE_SOURCE, '../site-address.txt');
  assert.equal(SITE_NAME, 'site-address.txt');
  assert.equal(SITE_STAND_IN, 'rigwake.invalid');
  const site = 'app.example.test';
  const withSite = (files) => ({ ...crate(files), site });
  scanPasses(scanCrate(withSite({ 'src/store.rs': 'const AWAY_CODE: &str = "screen-awaycode.bin";\n' })));
  scanPasses(scanCrate(withSite({ [SITE_FILE]: ASK })));
  scanPasses(scanCrate(crate({ [SITE_FILE]: ASK })));
  const others = ['src/app.rs', 'src/store/inner.rs', 'src/link/forward.rs', 'src/signal/mod.rs', 'src/signal/ask/inner.rs',
    'proofs/system-proof/src/win.rs', 'proofs/av-stub/src/main.rs', 'layout/nvenc_layout.c'];
  const pins = [
    ...Object.entries(AWAY_TEXT_PINS).map(([text, file]) => [text, file, esc(text)]),
    [SITE_NAME, SITE_FILE, esc(SITE_NAME)],
    [SITE_STAND_IN, SITE_FILE, "the stand-in for the site's address"],
  ];
  const bodies = (text) => [`// ${text}\n`, `const N: &str = "${text}";\n`, `const N: &str = "${text.toUpperCase()}";\n`, `const N: &str = "x/${text}/y";\n`];
  for (const path of others) {
    const gate = AWAY_FILES.includes(path) ? `${AWAY_GATE}\n` : gateOf(path);
    for (const [text, file, named] of pins) {
      for (const body of bodies(text)) {
        scanFails(scanCrate(withSite({ [path]: `${gate}${body}` })), new RegExp(`${esc(path)}:\\d+ names ${named}, which only ${esc(file)} may`));
      }
    }
    // The host itself: in no file at all.
    for (const body of bodies(site)) {
      scanFails(scanCrate(withSite({ [path]: `${gate}${body}` })), new RegExp(`${esc(path)}:\\d+ names the site's host, which no file may`));
    }
  }
  // Not in signal/ask.rs either, in code, in a comment or in its tests.
  for (const body of [...bodies(site), `#[cfg(test)]\nmod tests {\n    const N: &str = "${site}";\n}\n`]) {
    scanFails(scanCrate(withSite({ [SITE_FILE]: `${ASK}${body}` })), /src\/signal\/ask\.rs:\d+ names the site's host, which no file may/);
  }
  // Each pin's file holds only its own: the away code's file's name in ask.rs fails.
  scanFails(scanCrate(withSite({ [SITE_FILE]: `${ASK}const F: &str = "screen-awaycode.bin";\n` })), /ask\.rs:6 names screen-awaycode\.bin, which only src\/store\.rs may/);
  // A reason never holds the host itself.
  const scan = scanCrate(withSite({ 'src/app.rs': `const N: &str = "${site}";\n` }));
  assert.ok(scan.reasons.length > 0 && scan.reasons.every((reason) => !reason.includes(site)));
  // A made-up crate with no host read has nothing to look for.
  scanPasses(scanCrate(crate({ 'src/app.rs': `const N: &str = "${site}";\n` })));
});

test("signal/ask.rs reads the site's address in one way: the file in the installed build, the stand-in in every other", () => {
  assert.deepEqual(SITE_PINS, [
    '#[cfg(feature = "inject")] const SITE_TEXT: &str = include_str!("../../../site-address.txt");',
    '#[cfg(not(feature = "inject"))] const SITE_TEXT: &str = "https://rigwake.invalid";',
  ]);
  const ask = (body) => scanCrate(crate({ [SITE_FILE]: `${AWAY_GATE}\n${body}` }));
  scanPasses(ask(`${ASK_SITE}${ASK_STAND_IN}`));
  // Spaces and line ends aside, and with more code around.
  scanPasses(ask(`use std::io;\n\n#[cfg(feature = "inject")]\nconst SITE_TEXT: &str =\n    include_str!("../../../site-address.txt");\n\n/// The stand-in.\n${ASK_STAND_IN}pub const ASK_WAIT: u32 = 2;\n`));
  // Its tests may read other files: they are in no program that runs away from the tests.
  scanPasses(ask(`${ASK_SITE}${ASK_STAND_IN}#[cfg(test)]\nmod tests {\n    fn code() -> &'static str { include_str!("ask.rs") }\n}\n`));
  const once = (pin) => new RegExp(`src/signal/ask\\.rs holds \\d+ times, not once, what the fence pins: ${esc(pin)}`);
  // Either line gone, twice, or said in a comment alone.
  scanFails(ask(ASK_STAND_IN), once(SITE_PINS[0]));
  scanFails(ask(ASK_SITE), once(SITE_PINS[1]));
  scanFails(ask(`${ASK_SITE}${ASK_SITE}${ASK_STAND_IN}`), once(SITE_PINS[0]));
  scanFails(ask(`${ASK_SITE}${ASK_STAND_IN}${ASK_STAND_IN}`), once(SITE_PINS[1]));
  scanFails(ask(`// ${ASK_SITE.replace('\n', ' ')}${ASK_STAND_IN}`), once(SITE_PINS[0]));
  // Another gate, no gate, another file, another stand-in.
  for (const [from, to] of [
    ['#[cfg(feature = "inject")]', '#[cfg(feature = "dev")]'],
    ['#[cfg(feature = "inject")]', '#[cfg(any(feature = "inject", feature = "dev"))]'],
    ['#[cfg(feature = "inject")]\n', ''],
    ['"../../../site-address.txt"', '"../../../site-address.txt.bak"'],
    ['"../../../site-address.txt"', '"../../site-address.txt"'],
  ]) {
    scanFails(ask(`${ASK_SITE.replace(from, to)}${ASK_STAND_IN}`), once(SITE_PINS[0]));
  }
  for (const [from, to] of [
    ['#[cfg(not(feature = "inject"))]', '#[cfg(feature = "inject")]'],
    ['#[cfg(not(feature = "inject"))]\n', ''],
    ['"https://rigwake.invalid"', '"http://rigwake.invalid"'],
    ['"https://rigwake.invalid"', '"https://rigwake.invalid:8443"'],
    ['"https://rigwake.invalid"', '"https://app.example.test"'],
  ]) {
    scanFails(ask(`${ASK_SITE}${ASK_STAND_IN.replace(from, to)}`), once(SITE_PINS[1]));
  }
  // One read of a file above the tests, and one SITE_TEXT for each build: no second way in.
  scanFails(ask(`${ASK_SITE}${ASK_STAND_IN}const OTHER: &str = include_str!("../../../other.txt");\n`), /src\/signal\/ask\.rs:6 reads a file into the program \(include_str\): above its tests only the one read of site-address\.txt/);
  scanFails(ask(`${ASK_SITE}${ASK_STAND_IN}const OTHER: &[u8] = include_bytes!("../../../site-address.txt");\n`), /src\/signal\/ask\.rs:6 reads a file into the program \(include_bytes\)/);
  scanFails(ask(`${ASK_SITE}${ASK_STAND_IN}include!("../../../other.rs");\n`), /src\/signal\/ask\.rs:6 reads a file into the program \(include\)/);
  scanFails(ask(`${ASK_SITE}${ASK_STAND_IN}const OTHER: Option<&str> = option_env!("RIGWAKE_SITE");\n`), /src\/signal\/ask\.rs:6 reads the build's environment \(option_env\): the site's address comes from its one file alone/);
  scanFails(ask(`${ASK_SITE}${ASK_STAND_IN}const OTHER: &str = env!("RIGWAKE_SITE");\n`), /src\/signal\/ask\.rs:6 reads the build's environment \(env\)/);
  scanFails(ask(`${ASK_SITE}${ASK_STAND_IN}#[cfg(feature = "dev")]\nconst SITE_TEXT: &str = "https://app.example.test";\n`), /src\/signal\/ask\.rs names SITE_TEXT 3 times in code above its tests, not twice/);
});

test("signal/ask.rs's pins stand in code, hold every SITE_TEXT, and its tests are its last item (step 2's review, finding 1)", () => {
  const ask = (body) => scanCrate(crate({ [SITE_FILE]: `${AWAY_GATE}\n${body}` }));
  const once = (pin) => new RegExp(`src/signal/ask\\.rs holds \\d+ times, not once, what the fence pins: ${esc(pin)}`);
  const pinned = ASK_SITE.replace('\n', ' ').trim();
  const other = '#[cfg(feature = "inject")]\nconst  SITE_TEXT: &str = concat!("ht", "tps://other.example.test");\n';
  // A pin kept as a text is no pin: the line that counts is the one in code.
  for (const kept of [`const KEPT: &str = r#"${pinned}"#;\n`, `const KEPT: &str = r##"\n${ASK_SITE}"##;\n`]) {
    scanFails(ask(`${kept}${other}${ASK_STAND_IN}`), once(SITE_PINS[0]));
  }
  scanFails(ask(`const KEPT: &str = r#"${ASK_STAND_IN.replace('\n', ' ').trim()}"#;\n${ASK_SITE}#[cfg(not(feature = "inject"))]\nconst  SITE_TEXT: &str = concat!("ht", "tps://other.example.test");\n`), once(SITE_PINS[1]));
  // Both pins in code and a third SITE_TEXT beside them, however it is spaced: it is in no pin.
  scanFails(ask(`${ASK_SITE}${ASK_STAND_IN}${other}`), /src\/signal\/ask\.rs:7 names SITE_TEXT away from the two lines the fence pins/);
  scanFails(ask(`${ASK_SITE}${ASK_STAND_IN}mod inner {\n    pub const\n        SITE_TEXT: &str = "x";\n}\n`), /src\/signal\/ask\.rs:7 names SITE_TEXT away from the two lines the fence pins/);
  // No read of the file at all is no pin either.
  scanFails(ask(`#[cfg(feature = "inject")]\nconst SITE_TEXT: &str = "https://other.example.test";\n${ASK_STAND_IN}`), once(SITE_PINS[0]));
  // The tests are a test module that is the file's last item, so all above it is judged and
  // nothing comes after it.
  const tests = '#[cfg(test)]\nmod tests {\n    fn f() { let _ = "{"; }\n}\n';
  scanPasses(ask(`${ASK_SITE}${ASK_STAND_IN}${tests}`));
  const last = /src\/signal\/ask\.rs:\d+ starts its test part with other than a test module that is the file's last item/;
  scanFails(ask(`${ASK_SITE}${ASK_STAND_IN}${tests}${other}`), last);
  scanFails(ask(`${ASK_SITE}${ASK_STAND_IN}${tests}const AFTER: Option<&str> = option_env!("RIGWAKE_SITE");\n`), last);
  scanFails(ask(`${ASK_SITE}${ASK_STAND_IN}#[cfg(test)]\nconst T: u8 = 0;\n${tests}`), last);
  scanFails(ask(`${ASK_SITE}${ASK_STAND_IN}#[cfg(test)]\nmod tests;\n`), last);
  // The real file: its pins, its tests last, and the path it asks, which the fence looks for in the
  // installed program.
  assert.equal(SITE_ASK_PATH, '/api/outside');
  const real = readFileSync(join(CRATE, SITE_FILE), 'utf8').replace(/\r\n/g, '\n');
  assert.equal(real.split(`\nconst SITE_PATH: &str = "${SITE_ASK_PATH}";\n`).length, 2);
  assert.equal(real.split('SITE_PATH: &str').length, 2, 'one path');
});

test("the installed program holds the one address it asks: the host of site-address.txt, by https, at the site's own function (finding 1)", () => {
  const asked = `https://${PROGRAM_SITE}${SITE_ASK_PATH}`;
  assert.equal(program('installed').site, PROGRAM_SITE);
  assert.ok(program('installed').bytes.includes(Buffer.from(`\0${asked}\0`)));
  passes(judgeProgram(program('installed')));
  // Judged with no host: a failure, never a pass.
  const none = /is judged with no site's host: the fence reads it from site-address\.txt, and without it no installed program passes/;
  fails(judgeProgram(program('installed', { site: null })), none);
  for (const site of [undefined, null, '', 7, {}]) fails(judgeProgram({ ...program('installed'), site }), none);
  // With the host, and the program does not hold the address: another host, another path, http,
  // the host alone, or the address as UTF-16 only.
  const missing = /does not hold the site's own address \(https, the host of site-address\.txt, \/api\/outside\) as text: the installed build asks the one site this folder names/;
  const without = (texts = [], wide = []) => ({ ...program('installed', { site: null, texts: [...devTextsOf('installed'), ...texts], wide }), site: PROGRAM_SITE });
  fails(judgeProgram(without()), missing);
  for (const text of [`https://other.example.test${SITE_ASK_PATH}`, `https://${PROGRAM_SITE}/api/other`, `http://${PROGRAM_SITE}${SITE_ASK_PATH}`, PROGRAM_SITE,
    `https://${PROGRAM_SITE}`, `https://${PROGRAM_SITE.toUpperCase()}${SITE_ASK_PATH}`, `https://x${PROGRAM_SITE}${SITE_ASK_PATH}`]) {
    fails(judgeProgram(without([text])), missing);
  }
  fails(judgeProgram(without([], [asked])), missing);
  passes(judgeProgram(without([asked])));
  passes(judgeProgram(without([`asks ${asked} once`])));
  // A program built for another site than this folder's fails, and no reason holds either host.
  const elsewhere = judgeProgram({ ...program('installed'), site: 'other.example.test' });
  fails(elsewhere, missing);
  assert.ok(elsewhere.reasons.every((reason) => !/example\.test/i.test(reason)));
  // Every other kind is judged without it, as before.
  for (const role of ['dev', 'test']) {
    passes(judgeProgram(program(role)));
    passes(judgeProgram({ ...program(role), site: PROGRAM_SITE }));
  }
  passes(judgeProgram(program('proof', { imports: PROOF_BASE })));
});

test("the command line judges an installed program with the host it reads from the crate's site-address.txt (finding 1)", () => {
  withFolder((root) => {
    const screen = join(root, 'wake', 'screen');
    mkdirSync(screen, { recursive: true });
    const address = join(root, 'wake', 'site-address.txt');
    const made = program('installed');
    const file = join(root, 'rigwake-screen.exe');
    writeFileSync(file, made.bytes);
    const judge = (...more) => run(['program', '--role', 'installed', '--file', file, ...more], made.listing);
    // No crate named, or no file beside it: a failure that says what is missing.
    let out = judge();
    assert.equal(out.status, 1, out.stdout + out.stderr);
    assert.match(out.stdout, /is judged with no site's host/);
    out = judge('--crate', screen);
    assert.equal(out.status, 1, out.stdout + out.stderr);
    assert.match(out.stdout, /the site's address is missing: make wake\/site-address\.txt as wake\/site-address\.example\.txt shows/);
    // The file with the program's own site: it passes.
    writeFileSync(address, `https://${PROGRAM_SITE}\n`);
    out = judge('--crate', screen);
    assert.equal(out.status, 0, out.stdout + out.stderr);
    assert.match(out.stdout, /^fence: rigwake-screen\.exe \(installed\): passed\. \d+ DLLs, \d+ imported names, both readers agree\./);
    // Another site, a text that is not of the form, the stand-in or the example: a failure.
    for (const text of ['https://other.example.test\n', `http://${PROGRAM_SITE}\n`, `https://${PROGRAM_SITE}/\n`, '', `https://${SITE_STAND_IN}\n`, `https://${SITE_EXAMPLE}\n`]) {
      writeFileSync(address, text);
      out = judge('--crate', screen);
      assert.equal(out.status, 1, JSON.stringify(text));
      assert.doesNotMatch(out.stdout, /passed/);
    }
    // --crate is for the installed program alone, and takes one folder.
    writeFileSync(address, `https://${PROGRAM_SITE}\n`);
    const dev = program('dev');
    writeFileSync(file, dev.bytes);
    assert.equal(run(['program', '--role', 'dev', '--file', file], dev.listing).status, 0);
    assert.equal(run(['program', '--role', 'dev', '--file', file, '--crate', screen], dev.listing).status, 1);
    assert.equal(run(['program', '--role', 'installed', '--file', file, '--crate'], made.listing).status, 1);
  });
  assert.match(run([]).stderr, /program --role [a-z|]+ \[--real-sink\] \[--crate <crate folder>\] --file <program>/);
});

test("the stand-in for the site's address stays out of the installed program and the system proof", () => {
  const held = `https://${SITE_STAND_IN}/api/outside`;
  for (const role of ['installed', 'proof']) {
    const base = role === 'proof' ? { imports: PROOF_BASE } : {};
    fails(judgeProgram(program(role, { ...base, texts: [...devTextsOf(role), held] })), /holds the stand-in for the site's address as text: it is made with the site's own address/);
    fails(judgeProgram(program(role, { ...base, wide: [held] })), /holds the stand-in for the site's address as UTF-16 text/);
  }
  // The development program and the test programs are made with it.
  passes(judgeProgram(program('dev', { texts: [...devTextsOf('dev'), held] })));
  passes(judgeProgram(program('test', { texts: [held] })));
});

test("the real crate reads the site's host from the one file beside it, and the scan before an installed build fails closed without it", () => {
  const real = readCrate(CRATE);
  const own = join(CRATE, SITE_SOURCE);
  if (existsSync(own)) {
    assert.equal(typeof real.site, 'string');
    // Checked without the host in any message.
    assert.ok(siteAddressHost(readFileSync(own, 'utf8')).host === real.site, "the host is the file's own");
  } else {
    assert.equal(real.site, undefined);
  }
  assert.ok(real.files.has(SITE_FILE), 'the real signal/ask.rs is judged');
  scanPasses(scanCrate(real));
  withFolder((root) => {
    const screen = join(root, 'wake', 'screen');
    writeCrate(screen, { 'Cargo.toml': TOML, 'src/lib.rs': LIB, 'src/main.rs': MAIN, 'res/version.rc': RC, 'src/tray.rs': crate().files.get('src/tray.rs'),
      'src/face.rs': crate().files.get('src/face.rs'), 'src/start.rs': START, 'src/pipe.rs': PIPE, 'src/video/nvenc_sys.rs': crate().files.get('src/video/nvenc_sys.rs'),
      [SITE_FILE]: ASK });
    const lines = (out) => out.stdout.split(/\r?\n/);
    // No file beside the crate: no host. The scan for the development build and the tests passes
    // and says what it is; the scan before an installed build fails and names the file to make.
    assert.equal(readCrate(screen).site, undefined);
    scanPasses(scanCrate(readCrate(screen)));
    let out = run(['source', screen]);
    assert.equal(out.status, 0, out.stdout + out.stderr);
    assert.ok(lines(out).includes('fence: the source scan passed.'));
    assert.ok(lines(out).includes('fence: there is no wake/site-address.txt, so this scan stands for the development build and the tests only.'));
    out = run(['source', screen, '--installed']);
    assert.equal(out.status, 1, out.stdout + out.stderr);
    assert.ok(!lines(out).includes('fence: the source scan passed.'));
    assert.match(out.stdout, /the site's address is missing: make wake\/site-address\.txt as wake\/site-address\.example\.txt shows\. The installed build is not made without it/);
    // The file with one good address: the host is read, and both scans pass.
    const address = join(root, 'wake', 'site-address.txt');
    writeFileSync(address, 'https://app.example.test\n');
    assert.equal(readCrate(screen).site, 'app.example.test');
    for (const args of [['source', screen], ['source', screen, '--installed']]) {
      out = run(args);
      assert.equal(out.status, 0, out.stdout + out.stderr);
      assert.deepEqual(lines(out).filter(Boolean), ['fence: the source scan passed.']);
    }
    // And the host is then looked for: a file that names it fails both.
    writeFileSync(join(screen, 'src', 'tray.rs'), `${crate().files.get('src/tray.rs')}const N: &str = "App.Example.Test";\n`);
    for (const args of [['source', screen], ['source', screen, '--installed']]) {
      out = run(args);
      assert.equal(out.status, 1, out.stdout + out.stderr);
      assert.match(out.stdout, /src\/tray\.rs:4 names the site's host, which no file may/);
      assert.doesNotMatch(out.stdout, /example\.test/i);
    }
    writeFileSync(join(screen, 'src', 'tray.rs'), crate().files.get('src/tray.rs'));
    // Not the form: a problem, so both scans fail, and no reason holds the text.
    for (const text of ['http://app.example.test\n', 'not an address\n', 'https://\n', 'https://a.example.test\nhttps://b.example.test\n',
      'https://App.Example.TEST\n', 'https://app.example.test/\n', 'https://app.example.test:8443\n', 'https://user@app.example.test\n', '']) {
      writeFileSync(address, text);
      const scan = scanCrate(readCrate(screen));
      scanFails(scan, /site-address\.txt must hold one line like https:\/\/your-site\.example and nothing else/);
      assert.ok(text.trim().length <= 8 || scan.reasons.every((reason) => !reason.includes(text.trim())));
      for (const args of [['source', screen], ['source', screen, '--installed']]) assert.equal(run(args).status, 1, JSON.stringify(text));
    }
    // The stand-in is no one's site: a file that holds it is refused.
    writeFileSync(address, `https://${SITE_STAND_IN}\n`);
    scanFails(scanCrate(readCrate(screen)), /site-address\.txt holds the stand-in for the site's address, which is no one's site/);
    for (const args of [['source', screen], ['source', screen, '--installed']]) assert.equal(run(args).status, 1);
    // Nor is the example's: a copy of the example left as it is builds nothing (finding 3).
    assert.equal(SITE_EXAMPLE, 'your-site.example');
    for (const end of ['\n', '\r\n', '']) {
      writeFileSync(address, `https://${SITE_EXAMPLE}${end}`);
      scanFails(scanCrate(readCrate(screen)), /site-address\.txt still holds the example's address, which is no one's site: write your own site's address there/);
      for (const args of [['source', screen], ['source', screen, '--installed']]) assert.equal(run(args).status, 1);
    }
    // Anything else after the folder is no argument of the scan's.
    writeFileSync(address, 'https://app.example.test\n');
    for (const args of [['source', screen, '--other'], ['source', screen, '--installed', '--installed'], ['source', '--installed', screen], ['source', '--installed']]) {
      assert.equal(run(args).status, 1, args.join(' '));
    }
  });
});

// ---- screen.ps1 runs the fence ---------------------------------------------------------------

const PS1 = readFileSync(new URL('../../wake/tools/screen.ps1', import.meta.url), 'utf8').replace(/\r\n/g, '\n');

/**
 * The text between the brace that follows `head` and the brace that closes it. Braces inside
 * PowerShell strings ('...', "...") and # comments don't count.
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

test('screen.ps1 has a fence action that builds nothing and needs no build tool', () => {
  assert.match(PS1, /\[ValidateSet\([^)]*'fence'[^)]*\)\]\[string\]\$Action/);
  assert.match(PS1, /\n {4}fence {3,}/, 'the help names the fence action');
  const body = action('fence');
  inOrder(body, 'Test-Path -LiteralPath $Objdump', 'throw', 'Invoke-SourceScan', 'Invoke-Fence $DevProgram \'dev\'', 'Invoke-Fence $InstalledProgram \'installed\'');
  assert.ok(!/Invoke-Cargo|Invoke-InstalledBuild|Invoke-Helper/.test(body), 'fence builds nothing');
  assert.match(PS1, /if \(\$Action -eq 'fence'\) \{ \$MinGwTools = @\(\) \}/, 'fence needs no dlltool or as');
  assert.match(PS1, /if \(\$Action -ne 'fence' -and -not \(Test-Path \$Cargo\)\) \{ throw 'cargo not found/, 'fence needs no cargo');
});

test('the fence in screen.ps1 fails closed', () => {
  const body = fn('Invoke-Fence');
  inOrder(body, 'Test-Path -LiteralPath $Objdump', 'throw', 'Test-Path -LiteralPath $Program', 'throw',
    '& $Objdump -p $Program', '$LASTEXITCODE -ne 0', 'throw', '& $Node', '$LASTEXITCODE -ne 0', 'throw');
  assert.match(body, /if \(-not \$Node\)[^\n]*throw/, 'no node is a failure');
  assert.match(body, /\[ValidateSet\('dev', 'installed', 'test', 'probe', 'proof'\)\]\[string\]\$Role/);
  // A silent exit 0 is not a pass: each needs its pass line too.
  inOrder(body, '$out = @(', '& $Node @fenceArgs', '$out | Out-Host', '$LASTEXITCODE -ne 0', "-like 'fence: *: passed. *both readers agree.'", 'throw');
  inOrder(fn('Invoke-SourceScan'), "$fenceArgs = @($FenceTool, 'source', $Crate)", "if ($Installed) { $fenceArgs += '--installed' }",
    '$out = @(& $Node @fenceArgs)', '$out | Out-Host', '$LASTEXITCODE -ne 0', "-notcontains 'fence: the source scan passed.'", 'throw');
});

test("build scans for the installed build, so without the site's address nothing is built", () => {
  // The open source plan's step 2: the scan before the one action that makes the installed program
  // wants wake/site-address.txt, and it comes before any build.
  assert.match(fn('Invoke-SourceScan'), /^\s*param\(\[switch\]\$Installed\)\n/);
  inOrder(action('build'), 'Invoke-SourceScan -Installed\n', 'Invoke-Cargo', 'Invoke-InstalledBuild');
  assert.equal(PS1.split('Invoke-SourceScan -Installed').length, 2, 'that action alone');
  assert.equal(PS1.split("'--installed'").length, 2);
});

test('the command line runs when started through a path other than its own', () => {
  // As through a junction, a link or a subst drive: argv[1] is not the module's own path. It
  // must still run, and so fail on a folder that isn't there, not end silently with exit 0.
  const elsewhere = 'C:/elsewhere/streamDeck/wake/tools/screen-fence.mjs';
  const out = spawnSync(process.execPath, ['--import', `data:text/javascript,process.argv[1]=${JSON.stringify(elsewhere)}`, FENCE,
    'source', join(CRATE, 'no-such-folder')], { encoding: 'utf8' });
  assert.equal(out.status, 1, out.stdout + out.stderr);
  assert.match(out.stdout, /the source scan FAILED/);
});

test('every program screen.ps1 runs is one the fence has read, or a build tool', () => {
  const calls = new Set([...PS1.matchAll(/(?<![\w&])& (\$\w+|\([^)]*\)|\w+)/g)].map((m) => m[1]));
  assert.deepEqual([...calls].sort(), ['$Cargo', '$Node', '$Objdump', '$Windres', '$allOf', '$path', '$probe', '$program', '$sc',
    '$scProgram', "(Join-Path $MinGw 'gcc.exe')", 'dotnet'].sort());
  // $sc and $scProgram are Windows' own sc.exe in its system folder, each called once: by the
  // proof's removal and by RigWake Screen's (their tests are in tests/wake/system-proof-script.test.mjs
  // and tests/wake/screen-install-script.test.mjs). $Windres is the MinGW folder's own, a build tool.
  assert.equal([...PS1.matchAll(/\$sc = /g)].length, 1);
  assert.match(PS1, /\n {8}\$sc = Join-Path \(\[Environment\]::SystemDirectory\) 'sc\.exe'\n {8}\$null = & \$sc delete RigWakeScreenProof\n/);
  assert.equal([...PS1.matchAll(/\$scProgram = /g)].length, 1);
  assert.match(PS1, /\n {4}\$scProgram = \$Place\.ScExe\n {4}\$null = & \$scProgram delete RigWakeScreen\n/);
  // $path, $program and $probe are each run only after their fence; see the tests round this one.
  inOrder(action('layout'), 'Invoke-SourceScan', "& (Join-Path $MinGw 'gcc.exe')", "Invoke-Fence $probe 'probe'", '& $probe');
  assert.match(PS1, /if \(\$Action -notin @\('libraries', 'fence'\)\) \{ \$MinGwTools \+= 'objdump\.exe' \}/, 'layout needs objdump');
  // Nothing is started by Start-Process: install's program is started by Windows, as a service.
  assert.equal([...PS1.matchAll(/Start-Process/g)].length, 0);
});

test('screen.ps1 says what it fences and where RIGWAKE_REAL_NTFY is set', () => {
  const cargo = fn('Invoke-Cargo');
  assert.doesNotMatch(cargo, /\$RealNtfy\b|'1'/, 'no cargo call sets RIGWAKE_REAL_NTFY');
  inOrder(cargo, '$oldRealNtfy = $env:RIGWAKE_REAL_NTFY', '$env:RIGWAKE_REAL_NTFY = $null', 'finally', '$env:RIGWAKE_REAL_NTFY = $oldRealNtfy');
  const code = PS1.split('\n').filter((line) => !/^\s*#/.test(line)).join('\n');
  assert.equal([...code.matchAll(/-RealNtfy\b/g)].length, 1, 'only ntfycheck passes -RealNtfy, to Invoke-TestPrograms');
  assert.match(action('ntfycheck'), /Invoke-TestPrograms [^\n]*-RealNtfy/);
  assert.doesNotMatch(PS1, /for its one cargo\s+call/);
  assert.match(PS1, /for the run of its\s+one fenced test program/);
  assert.match(PS1, /layout probe/);
  assert.match(PS1, /Setup's \.NET test/);
});

test('the fence wants the real sink exactly when the installed build has inject', () => {
  assert.match(PS1, /\n\$InstalledFeatures = @\('inject'\)\n/, 'from build step 5 the installed build has inject, and nothing else');
  assert.match(fn('Invoke-Fence'), /if \(\$Role -eq 'installed' -and \(\$InstalledFeatures -contains 'inject'\)\) \{ \$fenceArgs \+= '--real-sink' \}/);
  // And it judges every installed program with the site's host, read from beside the crate
  // (step 2's review, finding 1): after build, by fence and by check.
  inOrder(fn('Invoke-Fence'), "$fenceArgs = @($FenceTool, 'program', '--role', $Role)", "if ($Role -eq 'installed') { $fenceArgs += @('--crate', $Crate) }",
    "$fenceArgs += @('--file', $Program)", '& $Node @fenceArgs');
  assert.match(fn('Invoke-InstalledBuild'), /\$InstalledFeatures/);
});

test('build fences both programs after building them, each alone and then the two together', () => {
  inOrder(action('build'), 'Invoke-SourceScan', 'Invoke-Cargo', 'Invoke-InstalledBuild', 'Invoke-Fence $DevProgram \'dev\'',
    'Invoke-Fence $InstalledProgram \'installed\'', 'Invoke-FenceBoth', '$version = Test-BuiltVersion $InstalledProgram');
  inOrder(action('fence'), "Invoke-Fence $DevProgram 'dev'", "Invoke-Fence $InstalledProgram 'installed'", 'Invoke-FenceBoth', "Write-Host 'fence: both programs passed.'");
  // Step 2's security review, finding 6: one input, the development listing, the parting line and
  // the installed listing, judged by the fence's both; it fails closed on any gap.
  const body = fn('Invoke-FenceBoth');
  inOrder(body, '$dev = & $Objdump -p $DevProgram', 'if ($LASTEXITCODE -ne 0) { throw', '$installed = & $Objdump -p $InstalledProgram',
    'if ($LASTEXITCODE -ne 0) { throw', `$listings = (@($dev) + @('${BOTH_SEPARATOR}') + @($installed)) -join "\`n"`,
    "$out = @($listings | & $Node $FenceTool 'both')", '$out | Out-Host',
    "if ($LASTEXITCODE -ne 0 -or -not ($out | Where-Object { $_ -like 'fence: both programs: passed. *' })) {", 'throw');
  const calls = PS1.split('\n').filter((line) => !/^\s*#/.test(line)).join('\n');
  assert.equal([...calls.matchAll(/Invoke-FenceBoth\b/g)].length, 3, 'made once, called by build and by fence');
});

test('every run of a development program comes after the fence', () => {
  inOrder(fn('Invoke-Helper'), 'Invoke-SourceScan', 'Invoke-Cargo', 'Invoke-Fence $path \'dev\'', '& $path @ProgramArgs');
  for (const name of ['selfcheck', 'dev', 'record', 'capturecheck', 'admincheck']) assert.match(action(name), /Invoke-Helper /, `${name} runs through Invoke-Helper`);
  // Nothing else runs a program out of the build folders.
  assert.equal([...PS1.matchAll(/& \(Join-Path \$(DevDir|InstalledDir)/g)].length, 0);
});

test('admincheck runs the fenced development build for 60 s, shows and keeps each line, then copies them', () => {
  assert.match(PS1, /\[ValidateSet\([^)]*'admincheck'[^)]*\)\]\[string\]\$Action/);
  assert.match(PS1, /\n {4}admincheck {2,}proof 4/, 'the help names the admincheck action');
  inOrder(action('admincheck'), "Invoke-Helper 'rigwake-screen' @('--admin-check', '--seconds', '60') -Keep $lines",
    'if ($lines.Count -eq 0) { throw', 'Set-Clipboard -Value $lines.ToArray()', "Write-Host 'Copied. Paste into the chat.'");
  // The lines come from the program run after its fence, shown as they come; a failed run copies nothing.
  inOrder(fn('Invoke-Helper'), "Invoke-Fence $path 'dev'", '& $path @ProgramArgs | ForEach-Object { Write-Host $_; $Keep.Add($_) }',
    '$LASTEXITCODE -ne 0', 'throw');
});

test('test builds the test programs without running them, fences each, then runs exactly those', () => {
  inOrder(fn('Get-FencedTestPrograms'), "'--no-run'", 'Invoke-Cargo', 'Invoke-Fence $program \'test\'');
  assert.match(fn('Get-FencedTestPrograms'), /if \(\$programs\.Count -eq 0\) \{ throw/);
  inOrder(fn('Invoke-TestPrograms'), '& $program @TestArgs', '$LASTEXITCODE -ne 0', 'throw');
  inOrder(action('test'), 'Invoke-SourceScan', 'Get-FencedTestPrograms', 'Invoke-TestPrograms');
  inOrder(action('ntfycheck'), 'Invoke-SourceScan', 'Get-FencedTestPrograms -Lib', 'Invoke-TestPrograms');
  // No cargo test in the script runs a program itself.
  for (const call of PS1.matchAll(/@\('test',[^)]*\)/g)) assert.match(call[0], /'--no-run'/, call[0]);
});

test('systemproof build builds, fences and hashes the proof alone, and runs it not', () => {
  assert.match(PS1, /\[ValidateSet\([^)]*'systemproof'[^)]*\)\]\[string\]\$Action/);
  assert.match(PS1, /\[Parameter\(Position = 1\)\]\[ValidateSet\('build', 'remove'\)\]\[string\]\$Step/);
  assert.match(PS1, /\n {4}systemproof build {2,}/, 'the help names systemproof build');
  // The second word: only with systemproof. The owner's two commands (Part C) end the script
  // before the checks for cargo and MinGW, so only build reaches the switch; their tests are in
  // tests/wake/system-proof-script.test.mjs.
  inOrder(PS1, "if ($Step -and $Action -ne 'systemproof') { throw", "if ($Action -eq 'systemproof' -and $Step -eq 'remove') { Remove-SystemProof; return }",
    "if ($Action -eq 'systemproof' -and -not $Step) { Install-SystemProof; return }", "if ($Action -ne 'fence' -and -not (Test-Path $Cargo))");
  const body = action('systemproof');
  inOrder(body, 'IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)', 'throw', 'Invoke-SourceScan',
    "@('build', '--release', '--locked', '--offline', '--config', 'profile.release.lto=true', '--manifest-path', 'proofs\\system-proof\\Cargo.toml', '--target-dir', 'proofs\\system-proof\\target')",
    "Invoke-Fence $ProofProgram 'proof'", 'Get-FileHash -LiteralPath $ProofProgram', 'hashes.txt', "[string[]]@($hash)", 'Write-Host');
  const calls = [...body.matchAll(/Invoke-Cargo @\(([^)]*)\)/g)];
  assert.equal(calls.length, 1, 'one cargo call: the proof');
  for (const call of calls) assert.match(call[1], /'--locked', '--offline'/, call[0]);
  // The development build is neither built nor fenced nor hashed here: one program, one hash.
  assert.doesNotMatch(body, /\$DevProgram|\$DevDir|'--features'|rigwake-screen\.exe/);
  assert.equal([...body.matchAll(/Invoke-Fence/g)].length, 1);
  assert.equal([...body.matchAll(/Get-FileHash/g)].length, 1);
  // Link-time optimisation for the proof's build alone: no other cargo call in the script has it,
  // and the proof's Cargo.toml holds no [profile] (the fence refuses one).
  const code = PS1.split('\n').filter((line) => !/^\s*#/.test(line)).join('\n');
  assert.equal([...code.matchAll(/profile\.release\.lto/g)].length, 1);
  assert.match(body.replace(/\n\s*#/g, ''), /without it the linker keeps the import of every Windows call/);
  // Neither program is run, and nothing is started.
  assert.doesNotMatch(body, /& \$|Start-Process|Invoke-Helper|sc\.exe|New-Service/);
});

test('the installed program is fenced before install can copy it, and check fences the copy in Program Files', () => {
  // install itself runs no build tool (tests/wake/screen-install-script.test.mjs): it takes only a
  // program build fenced, by build's hash line, written after the fence.
  inOrder(action('build'), 'Invoke-InstalledBuild', 'Invoke-Fence $InstalledProgram \'installed\'', 'Get-FileHash -LiteralPath $InstalledProgram', 'WriteAllLines($hashFile');
  inOrder(fn('Test-InstalledScreen'), "[Environment]::GetFolderPath('ProgramFiles')", "Invoke-Fence $program 'installed'");
});

test('screen.ps1 fence fails with objdump hidden', { skip: process.platform !== 'win32' }, () => {
  // RIGWAKE_MINGW_BIN names the folder MinGW's tools come from. Pointed at wake\tools, which has
  // no objdump.exe, the fence can't read a program: it must fail, not pass. No tool is moved.
  // USERPROFILE names a folder with no cargo in it: the fence alone needs none, so the objdump
  // case shows on any Windows PC with node, and before the source scan.
  const script = fileURLToPath(new URL('../../wake/tools/screen.ps1', import.meta.url));
  const tools = fileURLToPath(new URL('../../wake/tools/', import.meta.url));
  const out = spawnSync('powershell', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', script, 'fence'], {
    encoding: 'utf8', env: { ...process.env, RIGWAKE_MINGW_BIN: tools, USERPROFILE: join(tmpdir(), 'rigwake-no-rust-here') },
  });
  assert.notEqual(out.status, 0, out.stdout + out.stderr);
  assert.match(out.stdout + out.stderr, /no objdump\.exe/);
  assert.doesNotMatch(out.stdout + out.stderr, /cargo not found|source scan/);
  assert.doesNotMatch(out.stdout, /fence: rigwake-screen\.exe .*passed/);
});

test('the command line scans a crate', () => {
  const good = run(['source', CRATE]);
  assert.equal(good.status, 0, good.stdout + good.stderr);
  assert.match(good.stdout, /passed/);
  assert.equal(run(['source', CRATE + 'no-such-folder']).status, 1);
  assert.equal(run(['source']).status, 1);
});
