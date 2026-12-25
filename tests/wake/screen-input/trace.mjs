// Proof 2's keyboard trace (recordings/keyboard-A.txt): its reader, and its Live steps as the
// events the page would hand to typedStep. Test data only. Read by tests/wake/screen-input.test.mjs
// and by recordings/index.mjs, which makes the fuzz's keyboard-A recording from it.
import { readFileSync } from 'node:fs';

/** The trace's text, as committed. */
export const TRACE_TEXT = readFileSync(new URL('./recordings/keyboard-A.txt', import.meta.url), 'utf8');

const ESCAPES = { n: '\n', r: '\r', t: '\t', '"': '"', '\\': '\\' };
/** A quoted text of the trace, with its escapes read back. */
export function unquote(quoted) {
  return quoted.slice(1, -1).replace(/\\(u[0-9a-fA-F]{4}|.)/g,
    (_, e) => (e.length === 5 ? String.fromCharCode(parseInt(e.slice(1), 16)) : ESCAPES[e] ?? e));
}

/** A quoted text, as a pattern. */
export const Q = '("(?:[^"\\\\]|\\\\.)*")';
const yes = (word) => word === 'yes';
const num = (word) => (word === '-' ? null : Number(word));

/** Each kind of event line, and what it reads as. */
const LINES = [
  [/^(keydown|keyup) (box|line) key (\S+) code (\S+) kc (\S+) comp (yes|no)( repeat)?(?: sent (\S+))?$/,
    (m) => ({ kind: m[1], box: m[2], key: m[3], keyCode: num(m[5]), isComposing: yes(m[6]), repeat: Boolean(m[7]), sent: m[8] ?? null })],
  [/^composition (start|update|end) (box|line) len (\S+)$/,
    (m) => ({ kind: 'composition', what: m[1], box: m[2], len: num(m[3]) })],
  [/^beforeinput (box|line) (\S+) len (\S+) comp (yes|no) stopped (yes|no)(?: sent (\S+))?$/,
    (m) => ({ kind: 'beforeinput', box: m[1], inputType: m[2], len: num(m[3]), isComposing: yes(m[4]), stopped: yes(m[5]), sent: m[6] ?? null })],
  [new RegExp(`^input (box|line) (\\S+) len (\\S+) comp (yes|no) ${Q} caret (\\d+)-(\\d+)(?: diff back (\\d+) text ${Q})?$`),
    (m) => ({
      kind: 'input', box: m[1], inputType: m[2], len: num(m[3]), isComposing: yes(m[4]), value: unquote(m[5]),
      caret: [Number(m[6]), Number(m[7])], diff: m[8] === undefined ? null : { back: Number(m[8]), text: unquote(m[9]) },
    })],
  [new RegExp(`^set (\\w+) ${Q}$`), (m) => ({ kind: 'set', why: m[1], value: unquote(m[2]) })],
  [new RegExp(`^send( with Enter)? ${Q}$`), (m) => ({ kind: 'send', enter: Boolean(m[1]), text: unquote(m[2]) })],
  [new RegExp(`^done ${Q}$`), (m) => ({ kind: 'done', value: unquote(m[1]) })],
  [/^(focus|blur) (box|line)$/, (m) => ({ kind: m[1], box: m[2] })],
  [/^tap (\w+), keyboard (open|closed)$/, (m) => ({ kind: 'tap', what: m[1], open: m[2] === 'open' })],
  [/^keyboard (open|closed)$/, (m) => ({ kind: 'keyboard', open: m[1] === 'open' })],
  [/^full screen (on|off)$/, (m) => ({ kind: 'fullscreen', on: m[1] === 'on' })],
  [/^turned (\S+) (\S+)$/, (m) => ({ kind: 'turned', to: m[1], angle: Number(m[2]) })],
  [/^turn lock (\w+) (\w+)$/, (m) => ({ kind: 'lock', what: m[1], result: m[2] })],
];

/** The fixture as { keyboard, steps: [{ id, mode, title, exact, events }] }. Throws on a line it can't read. */
export function readTrace(text) {
  const trace = { keyboard: null, steps: [] };
  for (const [i, line] of text.split(/\r?\n/).entries()) {
    if (line === '' || line.startsWith('#')) continue;
    const where = `line ${i + 1}: ${line}`;
    const keyboard = line.match(/^Keyboard (\w)$/);
    if (keyboard) {
      trace.keyboard = keyboard[1];
      continue;
    }
    const head = line.match(/^(\S+) (live|compose), (.+): rebuilt exactly (yes|no|-) \((.+)\)$/);
    if (head) {
      trace.steps.push({ id: head[1], mode: head[2], title: head[3], exact: head[4], why: head[5], events: [] });
      continue;
    }
    const event = line.match(/^ {2}(\d+(?:\.\d+)?) (.+)$/);
    if (!event || !trace.steps.length) throw new Error(`not an event line inside a step, ${where}`);
    const read = LINES.map(([re, make]) => {
      const m = event[2].match(re);
      return m ? make(m) : null;
    }).find(Boolean);
    if (!read) throw new Error(`not a known event, ${where}`);
    trace.steps.at(-1).events.push({ at: Number(event[1]), ...read });
  }
  return trace;
}

/**
 * A Live step's events as the page would hand them to typedStep, each with its line: keys,
 * beforeinput, input (its value through `map`), the composition's start and end, `empty` for a
 * tap on Empty, and `empty` when the keyboard closes.
 */
export function liveEvents(s, map = (text) => text) {
  const out = [];
  let open = null;
  for (const e of s.events) {
    if (e.box === 'line') continue;
    const add = (ev) => out.push({ e, ev });
    if (e.kind === 'keydown') add({ type: 'keydown', key: e.key, keyCode: e.keyCode, isComposing: e.isComposing, at: e.at });
    else if (e.kind === 'beforeinput') add({ type: 'beforeinput', inputType: e.inputType, isComposing: e.isComposing, at: e.at });
    else if (e.kind === 'input') add({ type: 'input', value: map(e.value), isComposing: e.isComposing });
    else if (e.kind === 'composition' && e.what !== 'update') add({ type: `composition${e.what}` });
    else if (e.kind === 'tap' && e.what === 'empty') add({ type: 'empty' });
    if (e.kind === 'keyboard' || e.kind === 'tap') {
      if (open && !e.open) add({ type: 'empty' });
      open = e.open;
    }
  }
  return out;
}
