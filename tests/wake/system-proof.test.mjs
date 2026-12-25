// The reader of Proof S's two logs, wake/tools/system-proof-read.mjs: made-up service.log and
// probe.log texts, each row of the plan's table as yes, no and not seen, and the command run on
// made-up folders in the temp folder. Nothing here builds or runs the proof.
// Plan: docs/superpowers/plans/2026-12-19-rigwake-screen-full-access-proof-s.md, "The log".
// Run alone: node --test tests/wake/system-proof.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { ROWS, readProof, formatProof } from '../../wake/tools/system-proof-read.mjs';

const TOOL = fileURLToPath(new URL('../../wake/tools/system-proof-read.mjs', import.meta.url));

// The rows by a short name, in the table's order.
const [START, SESSION, MOVE, LOCK, FORMS, HEARD, NVIDIA, RIGHTS, AV] = ROWS;

const ALL = [true, true, true, true];
const NONE = [0, 0, 0, 0];
const REFUSED = [false, false, false, false];
const TAKEN_ERRS = [1409, 1409, 1409, 1409];

/** A good run's service.log, as objects: the service starts one child, the probe. */
const goodService = () => [
  { step: 'service_start', ms: 0, system: true, session: 0 },
  { step: 'console', ms: 1, session: 1 },
  { step: 'token', ms: 2, copied: true, err: 0 },
  { step: 'set_session', ms: 3, ok: true, err: 0 },
  { step: 'child', ms: 4, which: 'probe', ok: true, err: 0, try: 1 },
  { step: 'exit', ms: 40000, which: 'probe', code: 0 },
  { step: 'service_end', ms: 40001 },
];

/**
 * A good run's probe.log, as objects: stop thread B registers first on the secure desktop, then A
 * on the normal one; the owner locked, pressed the stop key and signed in again.
 */
const goodProbe = () => [
  { step: 'probe_start', ms: 0, system: true, session: 1, console: 1 },
  { step: 'capture', ms: 40, desktop: 'default', opened: true, encoder: true, frame: true, w: 1920, h: 1080, encoded: true, err: 0, new_thread: false },
  { step: 'hotkey', ms: 41, desktop: 'winlogon', on_desktop: true, taken: ALL, err: NONE, again: false },
  { step: 'hotkey', ms: 42, desktop: 'default', on_desktop: true, taken: ALL, err: NONE, again: false },
  { step: 'ready', ms: 43 },
  { step: 'desktop', ms: 5000, now: 'winlogon' },
  { step: 'move', ms: 5001, to: 'winlogon', ok: true, err: 0 },
  { step: 'capture', ms: 5030, desktop: 'winlogon', opened: true, encoder: true, frame: true, w: 1920, h: 1080, encoded: true, err: 0, new_thread: false },
  { step: 'heard', ms: 9000, desktop: 'winlogon', showing: 'winlogon', form: 4 },
  { step: 'desktop', ms: 15000, now: 'default' },
  { step: 'move', ms: 16501, to: 'default', ok: true, err: 0 },
  { step: 'capture', ms: 16520, desktop: 'default', opened: true, encoder: true, frame: true, w: 1920, h: 1080, encoded: false, err: 0, new_thread: false },
  { step: 'end', ms: 16521, why: 'done' },
];

/**
 * A run where Windows refused stop thread A all four forms on the normal desktop, because B held
 * them, and A took them again on the way back, after B gave them back.
 */
const refusedThenRetaken = () => {
  const probe = edit(goodProbe(), is('hotkey', { desktop: 'default' }), { taken: REFUSED, err: TAKEN_ERRS });
  const at = probe.findIndex(is('move', { to: 'default' }));
  const again = { step: 'hotkey', ms: 16500, desktop: 'default', on_desktop: true, taken: ALL, err: NONE, again: true };
  return [...probe.slice(0, at), again, ...probe.slice(at)];
};

const text = (lines) => lines.map((l) => (typeof l === 'string' ? l : JSON.stringify(l))).join('\n') + '\n';

/** The lines with `change` merged into every line `pick` finds. */
const edit = (lines, pick, change) => lines.map((l) => (pick(l) ? { ...l, ...change } : l));
/** The lines without those `pick` finds. */
const drop = (lines, pick) => lines.filter((l) => !pick(l));
const is = (step, more = {}) => (l) => l.step === step && Object.entries(more).every(([k, v]) => l[k] === v);
/** The lines with `line` put in before the first line `pick` finds. */
const before = (lines, pick, ...more) => {
  const at = lines.findIndex(pick);
  return [...lines.slice(0, at), ...more, ...lines.slice(at)];
};

/** Reads made-up logs; each is a list of objects and strings, or null for a missing file. */
function read({ service = goodService(), probe = goodProbe() } = {}) {
  return readProof({ service: service === null ? null : text(service), probe: probe === null ? null : text(probe) });
}
const row = (result, name) => result.rows.find((r) => r.row === name);
/** True when one of the notes matches the pattern. */
const noted = (result, pattern) => result.notes.some((n) => n.match(pattern) !== null);
const shows = (result, name) => row(result, name).shows;

// ---- A good run ---------------------------------------------------------------------------

test('a full good run: every row yes, the two rights not needed, no notes', () => {
  const result = read();
  assert.deepEqual(result.rows.map((r) => r.row), ROWS);
  for (const name of [START, SESSION, MOVE, LOCK, FORMS, HEARD, NVIDIA]) assert.equal(shows(result, name), 'yes', name);
  assert.equal(shows(result, RIGHTS), 'not needed');
  assert.equal(shows(result, AV), 'ask owner');
  assert.deepEqual(result.notes, []);
  for (const r of result.rows) assert.equal(typeof r.detail, 'string');
});

test('a good run: the details carry the numbers behind each row', () => {
  const result = read();
  assert.match(row(result, START).detail, /session 1, console 1/);
  assert.match(row(result, START).detail, /try 1/);
  assert.match(row(result, MOVE).detail, /1920 x 1080/);
  assert.match(row(result, NVIDIA).detail, /^capture on default: encoder yes, encoded yes$/);
  assert.match(row(result, HEARD).detail, /form 4/);
  assert.match(row(result, HEARD).detail, /by stop thread B on winlogon/);
  assert.match(row(result, FORMS).detail, /default: all four taken/);
  assert.doesNotMatch(row(result, FORMS).detail, /taken again/);
  assert.doesNotMatch(row(result, MOVE).detail, /new thread/);
});

// ---- Each row as no ---------------------------------------------------------------------

test('each row as no, with the number behind it', () => {
  const firstCapture = (l) => l.step === 'capture' && l.ms === 40;
  const cases = [
    [START, { service: edit(goodService(), is('child', { which: 'probe' }), { ok: false, err: 5 }) }, /err 5/],
    [START, { probe: edit(goodProbe(), is('probe_start'), { system: false }) }, /system no/],
    [START, { probe: edit(goodProbe(), is('probe_start'), { session: 2 }) }, /session 2, console 1/],
    [SESSION, { service: edit(goodService(), is('set_session'), { ok: false, err: 87 }) }, /err 87/],
    [MOVE, { probe: edit(goodProbe(), is('move', { to: 'winlogon' }), { ok: false, err: 170 }) }, /err 170/],
    [MOVE, { probe: edit(goodProbe(), is('capture', { desktop: 'winlogon' }), { opened: false, err: -2005270489 }) }, /opened no.*err -2005270489/],
    [MOVE, { probe: edit(goodProbe(), is('capture', { desktop: 'winlogon' }), { frame: false }) }, /frame no/],
    [MOVE, { probe: edit(goodProbe(), is('capture', { desktop: 'winlogon' }), { encoded: false }) }, /encoded no/],
    [LOCK, { probe: edit(goodProbe(), is('desktop', { now: 'winlogon' }), { now: 'other' }) }, /other/],
    [FORMS, { probe: edit(goodProbe(), is('hotkey', { desktop: 'winlogon' }), { taken: [true, false, true, true], err: [0, 1409, 0, 0] }) }, /form 2 refused, err 1409/],
    [FORMS, { probe: edit(goodProbe(), is('hotkey', { desktop: 'default' }), { taken: [false, true, true, false], err: [1409, 0, 0, 5] }) }, /form 1 refused, err 1409.*form 4 refused, err 5/],
    [FORMS, { probe: edit(goodProbe(), is('hotkey', { desktop: 'winlogon' }), { on_desktop: false }) }, /on the desktop no/],
    [HEARD, { probe: drop(goodProbe(), is('heard')) }, /^not heard, if the stop keys were pressed on the lock screen$/],
    [HEARD, { probe: edit(goodProbe(), is('heard'), { showing: 'default' }) }, /not heard, if the stop keys were pressed on the lock screen; heard while default showed 1 time/],
    [NVIDIA, { probe: edit(goodProbe(), firstCapture, { encoded: false, err: -8 }) }, /encoded no, err -8/],
    [NVIDIA, { probe: edit(goodProbe(), firstCapture, { encoder: false, encoded: false, err: 1 }) }, /encoder no, encoded no, err 1/],
  ];
  for (const [name, logs, detail] of cases) {
    const result = read(logs);
    assert.equal(shows(result, name), 'no', `${name}: ${JSON.stringify(logs)}`);
    assert.match(row(result, name).detail, detail, name);
  }
});

// ---- Each row as not seen ------------------------------------------------------------------

test('each row as not seen when a line it needs is missing', () => {
  const cases = [
    [START, { service: drop(goodService(), is('child', { which: 'probe' })) }],
    [START, { probe: drop(goodProbe(), is('probe_start')) }],
    [SESSION, { service: drop(goodService(), is('set_session')) }],
    [MOVE, { probe: drop(goodProbe(), is('move', { to: 'winlogon' })) }],
    [MOVE, { probe: drop(goodProbe(), is('capture', { desktop: 'winlogon' })) }],
    [MOVE, { probe: edit(goodProbe(), is('capture', { desktop: 'winlogon' }), { encoded: undefined }) }],
    [LOCK, { probe: drop(goodProbe(), is('desktop', { now: 'winlogon' })) }],
    [LOCK, { probe: drop(goodProbe(), is('ready')) }],
    [FORMS, { probe: drop(goodProbe(), is('hotkey', { desktop: 'winlogon' })) }],
    [FORMS, { probe: drop(goodProbe(), is('hotkey', { desktop: 'default' })) }],
    // Nothing heard, and the secure desktop never showed after ready.
    [HEARD, { probe: drop(drop(goodProbe(), is('heard')), is('desktop', { now: 'winlogon' })) }],
    // Nothing heard, and stop thread B did not hold all four on the secure desktop.
    [HEARD, { probe: edit(drop(goodProbe(), is('heard')), is('hotkey', { desktop: 'winlogon' }), { taken: [true, false, true, true] }) }],
    [HEARD, { probe: edit(drop(goodProbe(), is('heard')), is('hotkey', { desktop: 'winlogon' }), { on_desktop: false }) }],
    [NVIDIA, { probe: edit(goodProbe(), (l) => l.step === 'capture' && l.ms === 40, { encoded: undefined }) }],
    [NVIDIA, { probe: drop(goodProbe(), (l) => l.step === 'capture' && l.desktop === 'default') }],
  ];
  for (const [name, logs] of cases) assert.equal(shows(read(logs), name), 'not seen', `${name}: ${JSON.stringify(logs)}`);
});

test('a field of the wrong type makes its row not seen, with a note', () => {
  const cases = [
    [SESSION, { service: edit(goodService(), is('set_session'), { ok: 'yes' }) }, /line 4 \(set_session\): ok/],
    [START, { probe: edit(goodProbe(), is('probe_start'), { session: '1' }) }, /line 1 \(probe_start\): session/],
    [MOVE, { probe: edit(goodProbe(), is('move', { to: 'winlogon' }), { ok: 1 }) }, /line 7 \(move\): ok/],
    [FORMS, { probe: edit(goodProbe(), is('hotkey', { desktop: 'winlogon' }), { taken: [true, true, true] }) }, /line 3 \(hotkey\): taken/],
    [FORMS, { probe: edit(goodProbe(), is('hotkey', { desktop: 'winlogon' }), { taken: [true, true, true, 'yes'] }) }, /taken/],
    [HEARD, { probe: edit(goodProbe(), is('heard'), { form: 'Ctrl+Alt+Backspace' }) }, /line 9 \(heard\): form/],
    [NVIDIA, { probe: edit(goodProbe(), (l) => l.step === 'capture' && l.ms === 40, { encoded: 'yes' }) }, /line 2 \(capture\): encoded/],
  ];
  for (const [name, logs, note] of cases) {
    const result = read(logs);
    assert.equal(shows(result, name), 'not seen', name);
    assert.ok(noted(result, note), `${name}: ${result.notes.join(' / ')}`);
  }
});

test('yes is only JSON true: 1, "true" and "yes" are not', () => {
  for (const ok of [1, 'true', 'yes', null]) {
    assert.equal(shows(read({ service: edit(goodService(), is('set_session'), { ok }) }), SESSION), 'not seen', String(ok));
  }
});

// ---- The order rules -----------------------------------------------------------------------

test('the lock screen row wants the winlogon desktop line after ready', () => {
  const probe = goodProbe();
  const early = { step: 'desktop', ms: 30, now: 'winlogon' };
  const early4 = [...probe.slice(0, 4), early, ...drop(probe.slice(4), is('desktop', { now: 'winlogon' }))];
  assert.equal(shows(read({ probe: early4 }), LOCK), 'not seen');
});

test('the lock screen row: only the normal desktop after ready is not seen, another desktop is no', () => {
  assert.equal(shows(read({ probe: drop(goodProbe(), is('desktop', { now: 'winlogon' })) }), LOCK), 'not seen');
  const result = read({ probe: edit(goodProbe(), is('desktop', { now: 'winlogon' }), { now: 'screensaver' }) });
  assert.equal(shows(result, LOCK), 'no');
  assert.match(row(result, LOCK).detail, /screensaver/);
});

test('the move row wants the winlogon capture after the move, not before it', () => {
  const probe = goodProbe();
  const capture = probe.find(is('capture', { desktop: 'winlogon' }));
  const moved = drop(probe, is('capture', { desktop: 'winlogon' }));
  assert.equal(shows(read({ probe: before(moved, is('move', { to: 'winlogon' }), capture) }), MOVE), 'not seen');
});

test('the move row: a refused move, then one that worked, then the capture, is yes', () => {
  const refused = { step: 'move', ms: 5000, to: 'winlogon', ok: false, err: 5 };
  assert.equal(shows(read({ probe: before(goodProbe(), is('move', { to: 'winlogon' }), refused) }), MOVE), 'yes');
});

test('the forms row wants both first hotkey lines, one for each desktop', () => {
  const twice = edit(goodProbe(), is('hotkey', { desktop: 'winlogon' }), { desktop: 'default' });
  assert.equal(shows(read({ probe: twice }), FORMS), 'not seen');
  // A line with again true is no first line.
  const onlyAgain = edit(goodProbe(), is('hotkey', { desktop: 'winlogon' }), { again: true });
  assert.equal(shows(read({ probe: onlyAgain }), FORMS), 'not seen');
  assert.match(row(read({ probe: onlyAgain }), FORMS).detail, /no hotkey line for winlogon/);
});

// ---- The stop threads' fallback --------------------------------------------------------------

test('the forms row: A refused on the normal desktop, then taken again on the way back, is no, and says so', () => {
  const result = read({ probe: refusedThenRetaken() });
  assert.equal(shows(result, FORMS), 'no');
  assert.equal(row(result, FORMS).detail,
    'default: form 1 refused, err 1409, form 2 refused, err 1409, form 3 refused, err 1409, form 4 refused, err 1409, taken again after the other gave them back: yes; winlogon: on the desktop yes, all four taken');
  assert.deepEqual(result.notes, []);
  // The other rows are as in a good run.
  for (const name of [START, SESSION, MOVE, LOCK, HEARD, NVIDIA]) assert.equal(shows(result, name), 'yes', name);
});

test('the forms row: B refused on the secure desktop, then taken again when it showed', () => {
  const probe = edit(goodProbe(), is('hotkey', { desktop: 'winlogon' }), { taken: [true, false, true, true], err: [0, 1409, 0, 0] });
  const again = { step: 'hotkey', ms: 5002, desktop: 'winlogon', on_desktop: true, taken: ALL, err: NONE, again: true };
  const result = read({ probe: before(probe, is('move', { to: 'winlogon' }), again) });
  assert.equal(shows(result, FORMS), 'no');
  assert.match(row(result, FORMS).detail, /winlogon: on the desktop yes, form 2 refused, err 1409, taken again after the other gave them back: yes$/);
  // B held all four when the secure desktop showed, so the heard row stands as it is.
  assert.equal(shows(result, HEARD), 'yes');
});

test('the forms row: a refusal with no again line is not tried, and an again line still refused is no', () => {
  const notTried = read({ probe: edit(goodProbe(), is('hotkey', { desktop: 'default' }), { taken: REFUSED, err: TAKEN_ERRS }) });
  assert.match(row(notTried, FORMS).detail, /taken again after the other gave them back: not tried/);
  const stillRefused = refusedThenRetaken().map((l) => (l.again === true ? { ...l, taken: [true, true, false, true], err: [0, 0, 1409, 0] } : l));
  const result = read({ probe: stillRefused });
  assert.match(row(result, FORMS).detail, /taken again after the other gave them back: no, form 3 refused, err 1409/);
  assert.equal(shows(result, FORMS), 'no');
});

// ---- The heard row --------------------------------------------------------------------------

test('the heard row is judged by the desktop that showed, and names the thread that heard it', () => {
  // Stop thread A heard it while the secure desktop showed: yes, by A.
  const byA = read({ probe: edit(goodProbe(), is('heard'), { desktop: 'default' }) });
  assert.equal(shows(byA, HEARD), 'yes');
  assert.match(row(byA, HEARD).detail, /^heard while winlogon showed, by stop thread A on default, form 4$/);
  // When B did not move, a thread on default may be either.
  const notMoved = read({ probe: edit(edit(goodProbe(), is('heard'), { desktop: 'default' }), is('hotkey', { desktop: 'winlogon' }), { on_desktop: false }) });
  assert.match(row(notMoved, HEARD).detail, /by a stop thread on default/);
  // Heard by B while the normal desktop showed is not heard on the secure desktop.
  const normal = read({ probe: edit(goodProbe(), is('heard'), { showing: 'default' }) });
  assert.match(row(normal, HEARD).detail, /heard while default showed 1 time/);
  // A heard line with no showing is not judged.
  const noShowing = read({ probe: edit(goodProbe(), is('heard'), { showing: undefined }) });
  assert.equal(shows(noShowing, HEARD), 'no');
});

test('a stop key heard while the input desktop could not be read is not seen, with a note', () => {
  const result = read({ probe: edit(goodProbe(), is('heard'), { showing: 'unread' }) });
  assert.equal(shows(result, HEARD), 'not seen');
  assert.match(row(result, HEARD).detail, /heard while the input desktop could not be read/);
  assert.ok(noted(result, /^probe\.log line 9: a stop key was heard while the input desktop could not be read \(unread\)/), result.notes.join(' / '));
});

// ---- The unread desktop -------------------------------------------------------------------

test('an unread desktop line is not a desktop: a note, and the lock screen row does not count it', () => {
  const unread = { step: 'desktop', ms: 4000, now: 'unread' };
  const result = read({ probe: before(goodProbe(), is('desktop', { now: 'winlogon' }), unread) });
  assert.equal(shows(result, LOCK), 'yes');
  assert.equal(row(result, LOCK).detail, 'seen after ready: winlogon, default');
  assert.ok(noted(result, /^probe\.log line 6: the input desktop could not be read \(unread\); it is not counted as a desktop$/), result.notes.join(' / '));
  // Only unread after ready: not seen, not no.
  const only = read({ probe: edit(drop(goodProbe(), is('desktop', { now: 'default' })), is('desktop', { now: 'winlogon' }), { now: 'unread' }) });
  assert.equal(shows(only, LOCK), 'not seen');
});

// ---- The second way of the move -------------------------------------------------------------

test('the move row stays about the first way, and says how a new thread made after the switch did', () => {
  const second = (change = {}) => ({ step: 'capture', ms: 8000, desktop: 'winlogon', opened: true, encoder: true, frame: true, w: 1920, h: 1080, encoded: true, err: 0, new_thread: true, ...change });
  // The first way refused, the second worked: still no, with the second way's yes beside it.
  const refused = edit(goodProbe(), is('move', { to: 'winlogon' }), { ok: false, err: 170 });
  const result = read({ probe: before(refused, is('heard'), second()) });
  assert.equal(shows(result, MOVE), 'no');
  assert.match(row(result, MOVE).detail, /^move to winlogon refused, err 170; a new thread made after the switch: yes \(opened yes, frame yes 1920 x 1080, encoded yes\)$/);
  // The capture not opened again, and the second way failed too.
  const notOpened = edit(goodProbe(), (l) => l.step === 'capture' && l.ms === 5030, { opened: false, frame: false, encoded: false, err: -2 });
  const failed = read({ probe: before(notOpened, is('heard'), second({ opened: false, frame: false, encoded: false, err: 5 })) });
  assert.equal(shows(failed, MOVE), 'no');
  assert.match(row(failed, MOVE).detail, /a new thread made after the switch: no \(opened no, frame no, encoded no, err 5\)$/);
  // The first way failed and no second line came: not tried.
  assert.match(row(read({ probe: refused }), MOVE).detail, /a new thread made after the switch: not tried$/);
  assert.match(row(read({ probe: notOpened }), MOVE).detail, /a new thread made after the switch: not tried$/);
  // The new thread's line is not the capture after the move, nor the NVIDIA row's.
  const onlySecond = before(drop(goodProbe(), is('capture', { desktop: 'winlogon' })), is('heard'), second());
  assert.equal(shows(read({ probe: onlySecond }), MOVE), 'not seen');
  assert.match(row(read({ probe: onlySecond }), MOVE).detail, /no capture on winlogon after the move; a new thread made after the switch: yes/);
  const defaultSecond = before(drop(goodProbe(), (l) => l.step === 'capture' && l.ms === 40), is('hotkey'), second({ desktop: 'default' }));
  assert.equal(shows(read({ probe: defaultSecond }), NVIDIA), 'not seen');
});

// ---- The two rights ------------------------------------------------------------------------

test('the two rights: not needed when the probe started, needed when Windows said 1314, else not seen', () => {
  assert.equal(shows(read(), RIGHTS), 'not needed');
  assert.equal(row(read(), RIGHTS).detail, 'probe try 1 ok');
  const needed = read({ service: edit(goodService(), is('child', { which: 'probe' }), { ok: false, err: 1314 }) });
  assert.equal(shows(needed, RIGHTS), 'needed');
  assert.equal(row(needed, RIGHTS).detail, 'probe try 1 refused, err 1314');
  assert.equal(shows(needed, START), 'no');
  assert.equal(shows(read({ service: edit(goodService(), is('child', { which: 'probe' }), { ok: false, err: 5 }) }), RIGHTS), 'not seen');
  assert.equal(shows(read({ service: drop(goodService(), is('child')) }), RIGHTS), 'not seen');
});

test('a second try, or a child that is not the probe, is a field the reader does not take', () => {
  const second = read({ service: edit(goodService(), is('child'), { try: 2 }) });
  assert.ok(noted(second, /line 5 \(child\): try is not 1/), second.notes.join(' / '));
  const record = read({ service: before(goodService(), is('child'), { step: 'child', ms: 4, which: 'record', ok: true, err: 0, try: 1 }) });
  assert.ok(noted(record, /line 5 \(child\): which is not one of probe/), record.notes.join(' / '));
  assert.equal(shows(record, START), 'yes');
  const bytes = read({ service: edit(goodService(), is('exit'), { bytes: 48213 }) });
  assert.deepEqual(bytes.notes, []);
  assert.doesNotMatch(formatProof(bytes), /48213/);
});

// ---- The failure-only steps ------------------------------------------------------------------

test('dispatch: a known step, a fixed note with its number, and it explains the rows that need a child', () => {
  const result = read({ service: [{ step: 'dispatch', ms: 3, err: 1063 }] });
  assert.ok(noted(result, /^service\.log line 1: the service could not hand itself to Windows, err 1063$/), result.notes.join(' / '));
  assert.ok(!noted(result, /does not know/), result.notes.join(' / '));
  assert.equal(shows(result, START), 'not seen');
  assert.match(row(result, START).detail, /no child line for the probe; the service could not hand itself to Windows, err 1063/);
  assert.equal(shows(result, RIGHTS), 'not seen');
  assert.match(row(result, RIGHTS).detail, /^no child line for the probe; the service could not hand itself to Windows, err 1063$/);
});

test("controls: a known step, a fixed note with its number, and it explains the rows that need a child", () => {
  const result = read({ service: [{ step: 'controls', ms: 3, err: 5 }] });
  assert.ok(noted(result, /^service\.log line 1: Windows would not take the service's controls, so it could not say it runs or stopped, err 5$/), result.notes.join(' / '));
  assert.ok(!noted(result, /does not know/), result.notes.join(' / '));
  assert.equal(shows(result, START), 'not seen');
  assert.match(row(result, START).detail, /no child line for the probe; Windows would not take the service's controls.*err 5/);
});

test('dispatch and controls do not change a row whose child line is there', () => {
  const result = read({ service: [{ step: 'controls', ms: 0, err: 5 }, ...goodService()] });
  assert.equal(shows(result, START), 'yes');
  assert.doesNotMatch(row(result, START).detail, /controls/);
  assert.ok(noted(result, /service\.log line 1: Windows would not take/), result.notes.join(' / '));
});

test('stop_move: a known step with a fixed note, and it explains the secure desktop hotkey line', () => {
  const probe = goodProbe();
  const at = probe.findIndex(is('hotkey', { desktop: 'winlogon' }));
  const failed = (opened, err) => [
    ...probe.slice(0, at),
    { step: 'stop_move', ms: 41, opened, err },
    { ...probe[at], on_desktop: false },
    ...probe.slice(at + 1),
  ];
  const notOpened = read({ probe: failed(false, 5) });
  assert.ok(noted(notOpened, /^probe\.log line 3: stop thread B could not open the secure desktop, err 5$/), notOpened.notes.join(' / '));
  assert.ok(!noted(notOpened, /does not know/), notOpened.notes.join(' / '));
  assert.equal(shows(notOpened, FORMS), 'no');
  assert.match(row(notOpened, FORMS).detail, /winlogon: on the desktop no \(stop thread B could not open the secure desktop, err 5\)/);

  const notMoved = read({ probe: failed(true, 170) });
  assert.ok(noted(notMoved, /^probe\.log line 3: stop thread B opened the secure desktop but could not move there, err 170$/), notMoved.notes.join(' / '));
  assert.match(row(notMoved, FORMS).detail, /on the desktop no \(stop thread B opened the secure desktop but could not move there, err 170\)/);
});

test('panic: a known step in either log, a fixed note with its thread and line, and a cut log', () => {
  const service = [...goodService().slice(0, 4), { step: 'panic', ms: 5, thread: 'unnamed', line: 230 }];
  const probe = [...goodProbe().slice(0, 5), { step: 'panic', ms: 50, thread: 'capture', line: 412 }];
  const result = read({ service, probe });
  assert.ok(noted(result, /^service\.log line 5: the program ended on a fault of its own \(a panic\), on the thread unnamed, at line 230$/), result.notes.join(' / '));
  assert.ok(noted(result, /^probe\.log line 6: the program ended on a fault of its own \(a panic\), on the thread capture, at line 412$/), result.notes.join(' / '));
  assert.ok(!noted(result, /does not know/), result.notes.join(' / '));
  assert.ok(noted(result, /service\.log has no service_end line/), result.notes.join(' / '));
  // Each of the proof's thread names, and without them the note as before.
  for (const thread of ['main', 'watchdog', 'capture', 'capture_new', 'stop_a', 'stop_b', 'unnamed', 'other']) {
    const one = read({ probe: [{ step: 'panic', ms: 1, thread }] });
    assert.ok(noted(one, new RegExp(`on the thread ${thread}$`)), one.notes.join(' / '));
  }
  const bare = read({ probe: [{ step: 'panic', ms: 1 }] });
  assert.ok(noted(bare, /^probe\.log line 1: the program ended on a fault of its own \(a panic\)$/), bare.notes.join(' / '));
  // A thread name that is not one of the fixed words, or a file, is never printed.
  const odd = read({ probe: [{ step: 'panic', ms: 1, thread: 'C:\\Users\\Someone', line: 'src\\main.rs:12', file: 'main.rs' }] });
  assert.ok(noted(odd, /\(panic\): thread is not one of/), odd.notes.join(' / '));
  assert.ok(noted(odd, /\(panic\): line is not a whole number/), odd.notes.join(' / '));
  assert.doesNotMatch(formatProof(odd), /Someone|main\.rs/);
});

test('each failure-only step is known in its own log only', () => {
  const service = [...goodService(), { step: 'stop_move', ms: 50000, opened: false, err: 5 }];
  const probe = [...goodProbe(), { step: 'dispatch', ms: 20000, err: 1063 }, { step: 'controls', ms: 20001, err: 5 }];
  const result = read({ service, probe });
  assert.ok(noted(result, /service\.log line 8 has a step this reader does not know/), result.notes.join(' / '));
  assert.ok(noted(result, /probe\.log line 14 has a step this reader does not know/), result.notes.join(' / '));
  assert.ok(noted(result, /probe\.log line 15 has a step this reader does not know/), result.notes.join(' / '));
  assert.ok(!noted(result, /could not hand itself|could not open the secure desktop/), result.notes.join(' / '));
});

test('a failure-only step with a field of the wrong type: its number is not read, and nothing raw is printed', () => {
  const result = read({ service: [{ step: 'dispatch', ms: 3, err: 'C:\\Users\\Someone', path: 'C:\\Users\\Someone' }] });
  assert.ok(noted(result, /line 1 \(dispatch\): err is not a whole number/), result.notes.join(' / '));
  assert.ok(noted(result, /^service\.log line 1: the service could not hand itself to Windows, err not read$/), result.notes.join(' / '));
  assert.doesNotMatch(formatProof(result), /Someone/);
  const probe = read({ probe: [...goodProbe().slice(0, 2), { step: 'stop_move', ms: 41, opened: 'no', err: 5 }] });
  assert.ok(noted(probe, /\(stop_move\): opened is not true or false/), probe.notes.join(' / '));
  assert.ok(noted(probe, /probe\.log line 3: stop thread B could not move to the secure desktop, err 5/), probe.notes.join(' / '));
});

// ---- Cut, broken and missing logs -----------------------------------------------------------

test('a cut log: no end line is a note, and the antivirus row says so', () => {
  const result = read({ service: drop(goodService(), is('service_end')), probe: drop(goodProbe(), is('end')) });
  assert.ok(noted(result, /service\.log has no service_end line/), result.notes.join(' / '));
  assert.ok(noted(result, /probe\.log has no end line/), result.notes.join(' / '));
  assert.match(row(result, AV).detail, /cut/);
  assert.match(row(result, AV).detail, /possible alert/);
  for (const name of [START, SESSION, MOVE, LOCK, FORMS, HEARD, NVIDIA]) assert.equal(shows(result, name), 'yes', name);
});

test('an end that says timeout is a note', () => {
  const result = read({ probe: edit(goodProbe(), is('end'), { why: 'timeout' }) });
  assert.ok(noted(result, /timeout/), result.notes.join(' / '));
  assert.doesNotMatch(row(result, AV).detail, /possible alert/);
});

test('a line that is not JSON is a note with its line number, and the rest is read', () => {
  const probe = goodProbe();
  const broken = [...probe.slice(0, 2), '{"step":"hotkey", C:\\Users\\Someone\\secret', ...probe.slice(2)];
  const result = read({ probe: broken });
  assert.ok(noted(result, /probe\.log line 3 is not JSON/), result.notes.join(' / '));
  assert.equal(shows(result, FORMS), 'yes');
  assert.doesNotMatch(formatProof(result), /Someone|secret/);
});

test('a line with a step the reader does not know is a note, and its step is never printed', () => {
  const service = [...goodService().slice(0, 3), { step: 'C:\\Users\\Someone\\Desktop', ms: 3 }, ...goodService().slice(3)];
  const result = read({ service });
  assert.ok(noted(result, /service\.log line 4 has a step this reader does not know/), result.notes.join(' / '));
  assert.doesNotMatch(formatProof(result), /Someone|Desktop/);
  assert.equal(shows(result, SESSION), 'yes');
});

test('a probe step in the service log is a step that log does not know', () => {
  const result = read({ service: [...goodService(), { step: 'ready', ms: 50000 }] });
  assert.ok(noted(result, /service\.log line 8 has a step this reader does not know/), result.notes.join(' / '));
});

test('a missing file is a note, its rows are not seen, and the antivirus row says so', () => {
  const result = read({ service: null });
  assert.ok(noted(result, /service\.log is missing/), result.notes.join(' / '));
  for (const name of [START, SESSION]) assert.equal(shows(result, name), 'not seen', name);
  assert.equal(shows(result, RIGHTS), 'not seen');
  for (const name of [MOVE, LOCK, FORMS, HEARD, NVIDIA]) assert.equal(shows(result, name), 'yes', name);
  assert.match(row(result, AV).detail, /service\.log is missing/);
  assert.match(row(result, AV).detail, /possible alert/);
});

test('no string value is passed on unless it is one of the fixed words', () => {
  const probe = goodProbe().map((l) => ({ ...l, name: 'Someone', path: 'C:\\Users\\Someone' }));
  const odd = edit(edit(probe, is('desktop', { now: 'winlogon' }), { now: 'Someone-PC' }), is('heard'), { showing: 'Someone-PC' });
  const result = read({ probe: odd });
  const out = formatProof(result);
  assert.doesNotMatch(out, /Someone/);
  assert.equal(shows(result, LOCK), 'not seen');
  assert.ok(noted(result, /\(desktop\): now/), result.notes.join(' / '));
  assert.ok(noted(result, /\(heard\): showing/), result.notes.join(' / '));
});

test('it never throws on bad input', () => {
  const odd = ['null', '[]', '"step"', '42', '{"step":5}', '{}', '{"step":"move","to":{"a":1}}', '{"step":"hotkey","taken":null}', '\u0000'];
  for (const input of [undefined, null, 42, 'text', {}, { service: 42, probe: {} }, { service: odd.join('\n'), probe: odd.join('\r\n') }]) {
    const result = readProof(input);
    assert.equal(result.rows.length, ROWS.length);
    assert.equal(typeof formatProof(result), 'string');
  }
  const both = readProof({ service: '', probe: '' });
  assert.ok(noted(both, /service\.log is empty/), both.notes.join(' / '));
});

test('Windows line ends and a leading byte order mark are read', () => {
  const service = '\ufeff' + text(goodService()).replace(/\n/g, '\r\n');
  const result = readProof({ service, probe: text(goodProbe()) });
  assert.deepEqual(result.notes, []);
  assert.equal(shows(result, SESSION), 'yes');
});

// ---- What it prints -------------------------------------------------------------------------

test('it prints one line a row, shows first, then the notes', () => {
  const lines = formatProof(read()).split('\n');
  ROWS.forEach((name, i) => {
    assert.ok(lines[i].includes(name), lines[i]);
  });
  assert.match(lines[0], /^yes\s/);
  assert.match(lines[7], /^not needed\s/);
  assert.match(lines[8], /^ask owner\s/);
  assert.ok(lines.includes('Notes: none.'));
});

// ---- The command -------------------------------------------------------------------------

/** Runs the command on a fresh folder in the temp folder holding `files`, then removes it. */
function runOn(files) {
  const dir = mkdtempSync(join(tmpdir(), 'rigwake-system-proof-'));
  try {
    for (const [name, body] of Object.entries(files)) writeFileSync(join(dir, name), body);
    return spawnSync(process.execPath, [TOOL, dir], { encoding: 'utf8' });
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

test('the command on a good run: exit 0, and exactly this text', () => {
  const run = runOn({ 'service.log': text(goodService()), 'probe.log': text(goodProbe()) });
  assert.equal(run.status, 0, run.stderr);
  assert.deepEqual(run.stdout.trimEnd().split(/\r?\n/), [
    "yes        A service can start a program at the PC's screen, as the system: probe started on try 1; system yes; session 1, console 1",
    "yes        The token's session can be set: set_session ok",
    'yes        A thread holding a capture and an encoder can move, and the capture is made again: move to winlogon ok; capture on winlogon: opened yes, frame yes 1920 x 1080, encoded yes',
    'yes        The lock screen is on the secure desktop: seen after ready: winlogon, default',
    'yes        All four forms on both desktops at once: default: all four taken; winlogon: on the desktop yes, all four taken',
    'yes        A hotkey on the secure desktop is heard: heard while winlogon showed, by stop thread B on winlogon, form 4',
    'yes        The NVIDIA encoder as the system: capture on default: encoder yes, encoded yes',
    'not needed Whether the two rights must be switched on: probe try 1 ok',
    "ask owner  Antivirus: a log can't show it; ask the owner whether any alert showed",
    '',
    'Notes: none.',
  ]);
});

test('the command on a run where A was refused on the normal desktop and took the forms again on the way back', () => {
  const run = runOn({ 'service.log': text(goodService()), 'probe.log': text(refusedThenRetaken()) });
  assert.equal(run.status, 0, run.stderr);
  const lines = run.stdout.trimEnd().split(/\r?\n/);
  assert.equal(lines[4],
    'no         All four forms on both desktops at once: default: form 1 refused, err 1409, form 2 refused, err 1409, form 3 refused, err 1409, form 4 refused, err 1409, taken again after the other gave them back: yes; winlogon: on the desktop yes, all four taken');
  assert.equal(lines[5], 'yes        A hotkey on the secure desktop is heard: heard while winlogon showed, by stop thread B on winlogon, form 4');
  assert.equal(lines.at(-1), 'Notes: none.');
});

test('the command with one log: exit 0, and the missing one is a note', () => {
  const run = runOn({ 'probe.log': text(goodProbe()) });
  assert.equal(run.status, 0, run.stderr);
  assert.match(run.stdout, /service\.log is missing/);
});

test('the command on an empty folder: exit 1', () => {
  const run = runOn({});
  assert.equal(run.status, 1);
  assert.match(run.stdout, /service\.log is missing/);
  assert.match(run.stdout, /probe\.log is missing/);
});

test('the command with no folder: exit 1', () => {
  const run = spawnSync(process.execPath, [TOOL], { encoding: 'utf8' });
  assert.equal(run.status, 1);
});
