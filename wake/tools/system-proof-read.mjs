// The reader of Proof S's two logs. The proof program writes service.log and probe.log into its
// own folder, one JSON object a line; this file reads them and says, for each row of the plan's
// table, what the run showed: yes, no or not seen, and the numbers behind it.
// Plan: docs/superpowers/plans/2026-12-19-rigwake-screen-full-access-proof-s.md, "The log".
//
//   node wake/tools/system-proof-read.mjs <folder>
//        reads <folder>/service.log and <folder>/probe.log; prints one line a row, then the notes
//
// Exit 0 when at least one log could be read, 1 when neither could. It only reads.
// It never prints a log line, and never a string from a log unless it is one of the fixed words
// below: a log should hold no name or path, and this reader passes none on if one does.
import { readFileSync, realpathSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

// ---- The rows ---------------------------------------------------------------------------------

/** The design's rows, in the plan's order. The last can't be read from a log. */
export const ROWS = [
  "A service can start a program at the PC's screen, as the system",
  "The token's session can be set",
  'A thread holding a capture and an encoder can move, and the capture is made again',
  'The lock screen is on the secure desktop',
  'All four forms on both desktops at once',
  'A hotkey on the secure desktop is heard',
  'The NVIDIA encoder as the system',
  'Whether the two rights must be switched on',
  'Antivirus',
];

// ---- The lines, and their fields ------------------------------------------------------------

/**
 * The fixed words a log may hold. Only these are ever printed. A desktop is unread when the input
 * desktop could not be read just then: it is not counted as a desktop, and is a note.
 */
const DESKTOPS = ['default', 'winlogon', 'screensaver', 'other', 'unread'];
const WHICH = ['probe'];
const WHY = ['done', 'timeout'];
/** The threads a panic line may name: the proof's fixed thread names, and its two fallbacks. */
const THREADS = ['main', 'watchdog', 'capture', 'capture_new', 'stop_a', 'stop_b', 'unnamed', 'other'];

const bool = { ok: (v) => typeof v === 'boolean', what: 'not true or false' };
const int = { ok: (v) => Number.isSafeInteger(v), what: 'not a whole number' };
const count = { ok: (v) => Number.isSafeInteger(v) && v >= 0, what: 'not a whole number of 0 or more' };
const tries = { ok: (v) => v === 1, what: 'not 1' };
const words = (list) => ({ ok: (v) => list.includes(v), what: `not one of ${list.join(', ')}` });
const four = (kind) => ({ ok: (v) => Array.isArray(v) && v.length === 4 && v.every(kind.ok), what: `not four values, each ${kind.what.replace(/^not /, '')}` });
const since = { ok: (v) => typeof v === 'number' && Number.isFinite(v) && v >= 0, what: 'not a number of 0 or more' };

/**
 * Each log's steps and their fields. A field may be absent; a row that needs it is then not seen.
 * dispatch, controls, stop_move and panic are written on a failure only: see FAILURES.
 */
const PANIC = { thread: words(THREADS), line: count };
const SERVICE_STEPS = {
  dispatch: { err: int },
  controls: { err: int },
  panic: PANIC,
  service_start: { system: bool, session: count },
  console: { session: count },
  token: { copied: bool, err: int },
  set_session: { ok: bool, err: int },
  child: { which: words(WHICH), ok: bool, err: int, try: tries },
  exit: { which: words(WHICH), code: int },
  service_end: {},
};
const PROBE_STEPS = {
  probe_start: { system: bool, session: count, console: count },
  capture: { desktop: words(DESKTOPS), opened: bool, encoder: bool, frame: bool, w: count, h: count, encoded: bool, err: int, new_thread: bool },
  hotkey: { desktop: words(DESKTOPS), on_desktop: bool, taken: four(bool), err: four(int), again: bool },
  ready: {},
  desktop: { now: words(DESKTOPS) },
  move: { to: words(DESKTOPS), ok: bool, err: int },
  heard: { desktop: words(DESKTOPS), showing: words(DESKTOPS), form: count },
  end: { why: words(WHY) },
  stop_move: { opened: bool, err: int },
  panic: PANIC,
};

/**
 * The steps written on a failure only, each as a fixed plain note of what it means. A step with an
 * err field gets Windows' number after it, or "err not read".
 */
const FAILURES = {
  dispatch: () => 'the service could not hand itself to Windows',
  controls: () => "Windows would not take the service's controls, so it could not say it runs or stopped",
  stop_move: (f) =>
    f.opened === false
      ? 'stop thread B could not open the secure desktop'
      : f.opened === true
        ? 'stop thread B opened the secure desktop but could not move there'
        : 'stop thread B could not move to the secure desktop',
  panic: (f) =>
    `the program ended on a fault of its own (a panic)${f.thread !== undefined ? `, on the thread ${f.thread}` : ''}${f.line !== undefined ? `, at line ${f.line}` : ''}`,
};

/** A failure-only line as its fixed note, with its number. */
function failureText(line, steps) {
  const text = FAILURES[line.step](line.f);
  if (!Object.hasOwn(steps[line.step], 'err')) return text;
  return `${text}, err ${line.f.err !== undefined ? line.f.err : 'not read'}`;
}

/** Every failure-only line of a log, as a note by line number. */
function failureNotes(log, steps, notes) {
  for (const line of log.lines) {
    if (Object.hasOwn(FAILURES, line.step)) notes.push(`${log.name} line ${line.n}: ${failureText(line, steps)}`);
  }
}

/** Why a service started no child, from its dispatch and controls lines: a list of texts. */
const whyNoChild = (service) => service.lines.filter((l) => l.step === 'dispatch' || l.step === 'controls').map((l) => failureText(l, SERVICE_STEPS));
/** A text, with why the service started no child after it. */
const withWhy = (text, service) => [text, ...whyNoChild(service)].join('; ');

/**
 * One log as { name, present, empty, ended, lines }. Each line is { n, step, f }: its line number,
 * its step, and only the fields of the right type. Every fault is a note, by line number.
 */
function readLog(name, text, steps, endStep, notes) {
  const log = { name, present: typeof text === 'string', empty: false, ended: false, lines: [] };
  if (!log.present) {
    notes.push(`${name} is missing or could not be read`);
    return log;
  }
  const raw = text.replace(/^﻿/, '').split(/\r?\n/);
  for (const [i, line] of raw.entries()) {
    if (line.trim() === '') continue;
    const n = i + 1;
    const at = `${name} line ${n}`;
    let obj;
    try {
      obj = JSON.parse(line);
    } catch {
      notes.push(`${at} is not JSON`);
      continue;
    }
    if (obj === null || typeof obj !== 'object' || Array.isArray(obj)) {
      notes.push(`${at} is not a JSON object`);
      continue;
    }
    if (!Object.hasOwn(obj, 'step') || typeof obj.step !== 'string') {
      notes.push(`${at} has no step`);
      continue;
    }
    if (!Object.hasOwn(steps, obj.step)) {
      notes.push(`${at} has a step this reader does not know`);
      continue;
    }
    const step = obj.step;
    if (!Object.hasOwn(obj, 'ms')) notes.push(`${at} (${step}): ms is missing`);
    else if (!since.ok(obj.ms)) notes.push(`${at} (${step}): ms is ${since.what}`);
    const f = {};
    for (const [field, kind] of Object.entries(steps[step])) {
      if (!Object.hasOwn(obj, field)) continue;
      if (kind.ok(obj[field])) f[field] = obj[field];
      else notes.push(`${at} (${step}): ${field} is ${kind.what}`);
    }
    log.lines.push({ n, step, f });
  }
  log.empty = log.lines.length === 0 && raw.every((line) => line.trim() === '');
  log.ended = log.lines.some((l) => l.step === endStep);
  if (log.empty) notes.push(`${name} is empty`);
  else if (!log.ended) notes.push(`${name} has no ${endStep} line: the log is cut`);
  return log;
}

// ---- Judging a row ----------------------------------------------------------------------------

/** Collects a row's parts. Any no makes the row no; else any part not seen makes it not seen. */
function verdict() {
  let no = false;
  let unseen = false;
  const parts = [];
  return {
    yes(text) {
      parts.push(text);
    },
    no(text) {
      no = true;
      parts.push(text);
    },
    unseen(text) {
      unseen = true;
      parts.push(text);
    },
    /** A part judged elsewhere: 'yes', 'no' or 'unseen'. */
    as(state, text) {
      this[state](text);
    },
    /** A part that is said and does not change what the row shows. */
    also(text) {
      parts.push(text);
    },
    done() {
      return { shows: no ? 'no' : unseen ? 'not seen' : 'yes', detail: parts.join('; ') };
    },
  };
}

const yn = (b) => (b ? 'yes' : 'no');
const errOf = (line) => (line.f.err !== undefined && !Array.isArray(line.f.err) ? `, err ${line.f.err}` : '');
const first = (log, step, more = {}) => log.lines.find((l) => l.step === step && Object.entries(more).every(([k, v]) => l.f[k] === v));
const all = (log, step, more = {}) => log.lines.filter((l) => l.step === step && Object.entries(more).every(([k, v]) => l.f[k] === v));
/** The worst of some parts' states. */
const worst = (states) => (states.includes('no') ? 'no' : states.includes('unseen') ? 'unseen' : 'yes');

/** `child` `probe` `ok`; `probe_start` `system` yes and `session` equal to `console`. */
function startRow(service, probe) {
  const v = verdict();
  const kids = all(service, 'child', { which: 'probe' });
  const worked = kids.find((l) => l.f.ok === true);
  const refused = kids.filter((l) => l.f.ok === false);
  if (worked) v.yes(`probe started${worked.f.try !== undefined ? ` on try ${worked.f.try}` : ''}`);
  else if (refused.length > 0) v.no(`probe not started${errOf(refused[refused.length - 1])}`);
  else v.unseen(kids.length > 0 ? "the probe's child line has no ok" : withWhy('no child line for the probe', service));

  const start = first(probe, 'probe_start');
  if (!start) {
    v.unseen('no probe_start line');
    return v.done();
  }
  const { system, session, console: atScreen } = start.f;
  if (system === undefined) v.unseen('probe_start has no system');
  else v.as(system ? 'yes' : 'no', `system ${yn(system)}`);
  if (session === undefined || atScreen === undefined) v.unseen('probe_start has no session or no console');
  else v.as(session === atScreen ? 'yes' : 'no', `session ${session}, console ${atScreen}`);
  return v.done();
}

/** `set_session` `ok`. */
function sessionRow(service) {
  const v = verdict();
  const set = first(service, 'set_session');
  if (!set) {
    const token = first(service, 'token');
    v.unseen(token?.f.copied === false ? `no set_session line; the token was not copied${errOf(token)}` : 'no set_session line');
  } else if (set.f.ok === true) v.yes('set_session ok');
  else if (set.f.ok === false) v.no(`set_session refused${errOf(set)}`);
  else v.unseen('set_session has no ok');
  return v.done();
}

/** A capture line's opened, frame (with its size) and encoded, as one part. */
function capturePart(cap, fields) {
  const states = [];
  const said = fields.map((field) => {
    const value = cap.f[field];
    if (value === undefined) {
      states.push('unseen');
      return `${field} not read`;
    }
    states.push(value ? 'yes' : 'no');
    const size = field === 'frame' && value && cap.f.w !== undefined && cap.f.h !== undefined ? ` ${cap.f.w} x ${cap.f.h}` : '';
    return `${field} ${yn(value)}${size}`;
  });
  const state = worst(states);
  return { state, text: `capture on ${cap.f.desktop}: ${said.join(', ')}${state === 'no' ? errOf(cap) : ''}` };
}

/** A capture line of the capture thread itself, not of the new thread made after the switch. */
const ownCapture = (l, desk) => l.step === 'capture' && l.f.desktop === desk && l.f.new_thread !== true;

/**
 * The first way: `move` to `winlogon` `ok`, then the capture thread's `capture` `winlogon` with
 * `opened`, `frame` and `encoded`. The second way (a `capture` `winlogon` with `new_thread` yes)
 * is said beside it and does not change what the row shows.
 */
function moveRow(probe) {
  const v = verdict();
  const lines = probe.lines;
  const moves = lines.map((l, i) => [l, i]).filter(([l]) => l.step === 'move' && l.f.to === 'winlogon');
  const worked = moves.find(([l]) => l.f.ok === true);
  let failed = false;
  if (!worked) {
    const refused = moves.filter(([l]) => l.f.ok === false);
    if (refused.length > 0) {
      v.no(`move to winlogon refused${errOf(refused[refused.length - 1][0])}`);
      failed = true;
    } else v.unseen(moves.length > 0 ? 'the move to winlogon has no ok' : 'no move to winlogon');
  } else {
    v.yes('move to winlogon ok');
    const cap = lines.slice(worked[1] + 1).find((l) => ownCapture(l, 'winlogon'));
    if (!cap) v.unseen('no capture on winlogon after the move');
    else {
      const part = capturePart(cap, ['opened', 'frame', 'encoded']);
      v.as(part.state, part.text);
      failed = cap.f.opened === false;
    }
  }
  const second = first(probe, 'capture', { desktop: 'winlogon', new_thread: true });
  if (second) {
    const part = capturePart(second, ['opened', 'frame', 'encoded']);
    const shows = part.state === 'yes' ? 'yes' : part.state === 'no' ? 'no' : 'not read';
    v.also(`a new thread made after the switch: ${shows} (${part.text.replace(/^capture on winlogon: /, '')})`);
  } else if (failed) v.also('a new thread made after the switch: not tried');
  return v.done();
}

/** A `desktop` line with `now` `winlogon` after `ready`. An unread desktop is not counted. */
function lockRow(probe) {
  const v = verdict();
  const ready = probe.lines.findIndex((l) => l.step === 'ready');
  if (ready < 0) {
    v.unseen('no ready line');
    return v.done();
  }
  const read = probe.lines.slice(ready + 1).filter((l) => l.step === 'desktop' && l.f.now !== undefined && l.f.now !== 'unread');
  const seen = [...new Set(read.map((l) => l.f.now))];
  const list = seen.length > 0 ? `seen after ready: ${seen.join(', ')}` : 'no desktop line after ready';
  if (seen.includes('winlogon')) v.yes(list);
  else if (seen.some((d) => d !== 'default')) v.no(list);
  else v.unseen(list);
  return v.done();
}

/** A hotkey line's taken, as states and words: all four, or each refused form with its number. */
function takenPart(line) {
  const taken = line.f.taken;
  if (taken === undefined) return { state: 'unseen', said: ['taken not read'] };
  const refused = taken.flatMap((t, i) => (t ? [] : [i]));
  if (refused.length === 0) return { state: 'yes', said: ['all four taken'] };
  return { state: 'no', said: refused.map((i) => `form ${i + 1} refused${line.f.err !== undefined ? `, err ${line.f.err[i]}` : ''}`) };
}

/**
 * The two stop threads' first `hotkey` lines (`again` not true), `default` and `winlogon`, each
 * with all four `taken`; on `winlogon`, `on_desktop` yes. A desktop that was refused a form says
 * whether a line with `again` true then got all four.
 */
function formsRow(probe) {
  const v = verdict();
  for (const desk of ['default', 'winlogon']) {
    const line = probe.lines.find((l) => l.step === 'hotkey' && l.f.desktop === desk && l.f.again !== true);
    if (!line) {
      v.unseen(`no hotkey line for ${desk}`);
      continue;
    }
    const states = [];
    const said = [];
    if (desk === 'winlogon') {
      const on = line.f.on_desktop;
      states.push(on === undefined ? 'unseen' : on ? 'yes' : 'no');
      // A stop_move line says why stop thread B is not on the secure desktop.
      const why = on === false ? first(probe, 'stop_move') : undefined;
      const because = why ? ` (${failureText(why, PROBE_STEPS)})` : '';
      said.push(on === undefined ? 'on the desktop not read' : `on the desktop ${yn(on)}${because}`);
    }
    const taken = takenPart(line);
    states.push(taken.state);
    said.push(...taken.said);
    if (taken.state === 'no') {
      const again = first(probe, 'hotkey', { desktop: desk, again: true });
      const after = again ? takenPart(again) : null;
      const how = !after ? 'not tried' : after.state === 'yes' ? 'yes' : after.state === 'no' ? `no, ${after.said.join(', ')}` : 'not read';
      said.push(`taken again after the other gave them back: ${how}`);
    }
    v.as(worst(states), `${desk}: ${said.join(', ')}`);
  }
  return v.done();
}

/**
 * A `heard` line with `showing` `winlogon`; its `desktop` names the thread that heard it. No when
 * stop thread B held all four forms on the secure desktop, that desktop showed after `ready`, and
 * nothing was heard while it showed.
 */
function heardRow(probe) {
  const v = verdict();
  const heard = all(probe, 'heard');
  const bLine = probe.lines.find((l) => l.step === 'hotkey' && l.f.desktop === 'winlogon' && l.f.again !== true);
  const bMoved = bLine?.f.on_desktop === true;
  const who = (l) => (l.f.desktop === 'winlogon' ? 'stop thread B on winlogon' : l.f.desktop === 'default' ? (bMoved ? 'stop thread A on default' : 'a stop thread on default') : 'a stop thread whose desktop is not read');
  const secure = heard.filter((l) => l.f.showing === 'winlogon');
  const read = secure.find((l) => l.f.form !== undefined);
  const ready = probe.lines.findIndex((l) => l.step === 'ready');
  const shown = ready >= 0 && probe.lines.slice(ready + 1).some((l) => l.step === 'desktop' && l.f.now === 'winlogon');
  const bHeld = all(probe, 'hotkey', { desktop: 'winlogon', on_desktop: true }).some((l) => takenPart(l).state === 'yes');
  if (read) v.yes(`heard while winlogon showed, by ${who(read)}, form ${read.f.form}`);
  else if (secure.length > 0) v.unseen('heard while winlogon showed, but its form is not read');
  else if (heard.some((l) => l.f.showing === 'unread')) v.unseen('heard while the input desktop could not be read');
  else if (bHeld && shown) v.no('not heard, if the stop keys were pressed on the lock screen');
  else v.unseen('nothing heard while winlogon showed');
  const normal = heard.filter((l) => l.f.showing === 'default').length;
  if (normal > 0) v.yes(`heard while default showed ${normal} ${normal === 1 ? 'time' : 'times'}`);
  return v.done();
}

/** The capture thread's first `capture` line, which is on `default`: `encoder` yes and `encoded` yes. */
function nvidiaRow(probe) {
  const v = verdict();
  const cap = probe.lines.find((l) => l.step === 'capture' && l.f.new_thread !== true);
  if (!cap || cap.f.desktop !== 'default') v.unseen('no first capture on default');
  else {
    const part = capturePart(cap, ['encoder', 'encoded']);
    v.as(part.state, part.text);
  }
  return v.done();
}

/** The probe's `child` line: not needed when it is ok, needed when its `err` is 1314, else not seen. */
function rightsRow(service) {
  const kid = first(service, 'child', { which: 'probe' });
  if (!kid) return { shows: 'not seen', detail: withWhy('no child line for the probe', service) };
  const tried = kid.f.try !== undefined ? ` try ${kid.f.try}` : ' try not read';
  const went = kid.f.ok === undefined ? ' not read' : kid.f.ok ? ' ok' : ` refused${errOf(kid)}`;
  const detail = `probe${tried}${went}`;
  if (kid.f.ok === true) return { shows: 'not needed', detail };
  if (kid.f.err === 1314) return { shows: 'needed', detail };
  return { shows: 'not seen', detail };
}

/** A note for each line that holds the word unread: the input desktop could not be read then. */
function unreadNotes(probe, notes) {
  for (const line of probe.lines) {
    if (line.step === 'desktop' && line.f.now === 'unread') {
      notes.push(`probe.log line ${line.n}: the input desktop could not be read (unread); it is not counted as a desktop`);
    }
    if (line.step === 'heard' && line.f.showing === 'unread') {
      notes.push(`probe.log line ${line.n}: a stop key was heard while the input desktop could not be read (unread); it is not counted for a desktop`);
    }
  }
}

/** Not in a log. A missing, empty or cut log is said plainly: the plan reads that as a possible alert. */
function antivirusRow(logs) {
  const faults = logs.flatMap((log) => {
    if (!log.present) return [`${log.name} is missing`];
    if (log.empty) return [`${log.name} is empty`];
    if (!log.ended) return [`${log.name} is cut`];
    return [];
  });
  const ask = "a log can't show it; ask the owner whether any alert showed";
  return { shows: 'ask owner', detail: faults.length > 0 ? `${ask}; ${faults.join(', ')}: the plan reads that as a possible alert` : ask };
}

// ---- The reader -------------------------------------------------------------------------------

/**
 * Reads the two logs' texts (null for a file that could not be read) and gives { rows, notes }:
 * each row as { row, shows, detail }, in the order of ROWS. It never throws.
 */
export function readProof(input) {
  const { service: serviceText = null, probe: probeText = null } = input !== null && typeof input === 'object' ? input : {};
  const notes = [];
  const service = readLog('service.log', serviceText, SERVICE_STEPS, 'service_end', notes);
  const probe = readLog('probe.log', probeText, PROBE_STEPS, 'end', notes);
  failureNotes(service, SERVICE_STEPS, notes);
  failureNotes(probe, PROBE_STEPS, notes);
  unreadNotes(probe, notes);
  const end = first(probe, 'end');
  if (end?.f.why === 'timeout') notes.push('probe.log: its end line says timeout, so the watchdog ended the probe');
  const judged = [
    startRow(service, probe),
    sessionRow(service),
    moveRow(probe),
    lockRow(probe),
    formsRow(probe),
    heardRow(probe),
    nvidiaRow(probe),
    rightsRow(service),
    antivirusRow([service, probe]),
  ];
  return { rows: judged.map((r, i) => ({ row: ROWS[i], ...r })), notes };
}

/** The text the command prints: one line a row, the shows first, then the notes. */
export function formatProof({ rows, notes }) {
  const out = rows.map((r) => `${r.shows.padEnd(11)}${r.row}: ${r.detail}`);
  out.push('', notes.length > 0 ? 'Notes:' : 'Notes: none.');
  for (const note of notes) out.push(`  - ${note}`);
  return out.join('\n');
}

// ---- The command ------------------------------------------------------------------------------

function main(args) {
  if (args.length !== 1) {
    console.log('usage: node wake/tools/system-proof-read.mjs <folder>');
    return 1;
  }
  const readText = (file) => {
    try {
      return readFileSync(join(args[0], file), 'utf8');
    } catch {
      return null;
    }
  };
  const service = readText('service.log');
  const probe = readText('probe.log');
  console.log(formatProof(readProof({ service, probe })));
  return service === null && probe === null ? 1 : 0;
}

/** True when two paths name the same file once links are followed; false if either can't be read. */
function sameFile(a, b) {
  try {
    return realpathSync.native(a).toLowerCase() === realpathSync.native(b).toLowerCase();
  } catch {
    return false;
  }
}

// Run as a command only when this file is node's entry, as screen-fence.mjs does: import.meta.main
// where node has it, else the two real paths compared.
const self = fileURLToPath(import.meta.url);
const isMain = typeof import.meta.main === 'boolean' ? import.meta.main : Boolean(process.argv[1]) && sameFile(process.argv[1], self);
if (isMain) process.exitCode = main(process.argv.slice(2));
