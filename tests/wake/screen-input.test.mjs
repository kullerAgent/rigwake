// The screen page's input logic, wake/app/screen-input.js. The typing part: what changed in the
// hidden box, its parts, the tail, which keys are real, and the rule for setting the box. Each is
// checked on its own, then against proof 2's keyboard trace (keyboard A), which is read from its
// fixture and replayed event by event. Then the inp codec and the sender, and the gesture sorter.
// Run alone: node --test tests/wake/screen-input.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { isDeepStrictEqual } from 'node:util';
import {
  FILLER, TAIL_MOST, TAIL_KEEP, BACK_MOST, ENTER_JOIN_MS, REAL_KEYS, TYPED_START, TYPED_NOTES,
  typedDiff, typedParts, tailAfter, tailOf, realKey, writeBox, typedStep, secretStep,
  INP, INP_KEYS, HELD_KEYS, INP_REASONS, reasonOf, buildInp, readInp, readInpAnswer,
  RESEND_MS, HEARTBEAT_MS, MOVE_GAP_MS, UNANSWERED_MS, UNANSWERED_EVERY_MS, WHEEL_EVERY_MS, ROOM_EVENTS, ROOM_BYTES,
  TEXT_PACE, BACK_PACE, SENDER_START, inpSender,
  HOLD_MS, CTL_SLOP, SNAP_MS, SNAP_SLOP, TWO_TAP_MS, ZOOM_RATIO, ZOOM_LEAST, SCROLL_START, RING_FROM_MS, BAR_REACH,
  FLING_MIN, FLING_MOST, FLING_WINDOW_MS, FLING_TAU_MS, FLING_STOP, SORT_START, sortTouch,
  PAD_CURVE, PAD_SPEED_WINDOW_MS, PAD_SPAN_LEAST_MS, PAD_START, NOTCH_PX, NOTCH_UNITS, gainAt, padStep, wheelUnits, flingStep,
  LOCK_MS, KEY_REPEAT_AFTER_MS, KEY_REPEAT_EVERY_MS, KEYBOARD_LEAST, KEYBOARD_GONE_MS, MOD_KEYS, MODS_OFF, modsAfter, chordOf, lockMoves,
  PASTE_AT_ONCE, PASTE_MOST, pasteCheck, typedItems,
} from '../../wake/app/screen-input.js';
import * as input from '../../wake/app/screen-input.js';
import { standInHelper, playRun } from './screen-input/helper.mjs';
import { RECORDINGS } from './screen-input/recordings/index.mjs';
import { SEEDS, playSeed, replayFile, writeReplays } from './screen-input/fuzz.mjs';
import { TRACE_TEXT, Q, unquote, readTrace, liveEvents } from './screen-input/trace.mjs';

/** The shared vectors, which the helper's tests and wake/tools/screen-vectors.mjs read too. */
const VECTORS = JSON.parse(readFileSync(new URL('../../wake/screen-vectors.json', import.meta.url), 'utf8'));
const fromHex = (hex) => Uint8Array.from(hex.match(/../g) ?? [], (pair) => parseInt(pair, 16));
const toHex = (bytes) => [...bytes].map((b) => b.toString(16).padStart(2, '0')).join('');

const NBSP = '\xA0';
const DOT = '\xB7';

// ---- Proof 2's trace: reading the fixture -----------------------------------
// The reader is shared with the fuzz's keyboard-A recording: screen-input/trace.mjs.

const TRACE = readTrace(TRACE_TEXT);
const step = (id) => TRACE.steps.find((s) => s.id === id);
const LIVE = TRACE.steps.filter((s) => s.mode === 'live');

/** The only texts the fixture may hold: the fixed phrases, in the forms the probe allowed. */
const PHRASE_FORMS = ['The quick brown fox 123 !? ', 'teh ', 'the ', 'hello world ', 'open the pod bay doors. '];

/** Why a line of a fixture can't be committed: a size in px, a screen line, or text not from a fixed phrase. */
function problemsOf(text) {
  const problems = [];
  for (const [i, line] of text.split(/\r?\n/).entries()) {
    if (line.startsWith('#')) continue;
    if (/\d\s*px\b/.test(line)) problems.push(`line ${i + 1}: a size in px`);
    if (/^ +\S+ screen:/.test(line)) problems.push(`line ${i + 1}: a screen line`);
    if (/[^\x20-\x7E\xB7]/.test(line)) problems.push(`line ${i + 1}: a character that isn't plain text or the dot`);
    // Every quoted text but a diff's (the end of the box just before it) starts like a phrase.
    for (const [, quoted] of line.matchAll(new RegExp(`(?<!diff back \\d+ text )${Q}`, 'g'))) {
      let shown = unquote(quoted);
      if (shown.startsWith(NBSP)) shown = shown.slice(1);
      const kept = shown.replace(new RegExp(`${DOT}+$`), '');
      const fixed = PHRASE_FORMS.some((form) => form.toLowerCase().startsWith(kept.toLowerCase()));
      if (!fixed || kept.includes(DOT) || kept.includes(NBSP)) problems.push(`line ${i + 1}: text that is not a fixed phrase`);
    }
    const diff = line.match(new RegExp(`${Q} caret \\d+-\\d+ diff back \\d+ text ${Q}$`));
    if (diff && !unquote(diff[1]).endsWith(unquote(diff[2]))) problems.push(`line ${i + 1}: a diff that is not the end of its box`);
  }
  return problems;
}

// ---- Proof 2's trace: what it is, and what it shows -------------------------

test('the fixture reads whole: keyboard A, its 20 steps, every line a known event', () => {
  assert.equal(TRACE.keyboard, 'A');
  assert.deepEqual(TRACE.steps.map((s) => s.id), [
    'L1', 'L2', 'L3', 'L4', 'L5', 'L6', 'L7', 'Lhold', 'Lcaret', 'Lmid', 'Ltap', 'Lview',
    'C1', 'C2', 'C3', 'C4', 'C5', 'C6', 'C7', 'Cfocus',
  ]);
  for (const s of TRACE.steps) {
    assert.ok(s.events.length > 0, `${s.id} has events`);
    assert.equal(s.events[0].kind, 'set', `${s.id} starts with the box set`);
    assert.equal(s.events.at(-1).kind, 'done', `${s.id} ends with Done`);
  }
});

test('the fixture holds no size in px, no screen line, and no text but the fixed phrases and dots', () => {
  assert.deepEqual(problemsOf(TRACE_TEXT), []);
  // The guard itself finds each kind of problem.
  assert.equal(problemsOf('  5.8 screen: keyboard 12 px, layout 9 px').length, 2);
  assert.deepEqual(problemsOf('  1 tap picture, keyboard 7px'), ['line 1: a size in px']);
  assert.deepEqual(problemsOf('  1 done "\\u00a0my own words"'), ['line 1: text that is not a fixed phrase']);
  assert.deepEqual(problemsOf(`  1 done "hel${DOT}lo"`), ['line 1: text that is not a fixed phrase']);
  assert.equal(problemsOf('  1 done "caf\xE9"').length, 2);
  assert.deepEqual(problemsOf(`  1 done "\\u00a0hello world ${DOT}${DOT}"`), []);
  assert.deepEqual(problemsOf('  1 input box insertText len 1 comp no "\\u00a0he" caret 3-3 diff back 0 text "e"'), []);
  assert.deepEqual(problemsOf('  1 input box insertText len 1 comp no "\\u00a0he" caret 3-3 diff back 0 text "my"'),
    ['line 1: a diff that is not the end of its box']);
});

test('the trace: a held Backspace repeats about 18 times a second, after about 0.4 s', () => {
  const downs = step('Lhold').events.filter((e) => e.kind === 'keydown' && e.key === 'Backspace').map((e) => e.at);
  assert.equal(downs.length, 30);
  const gaps = downs.slice(1).map((at, i) => at - downs[i]);
  assert.ok(gaps[0] > 350 && gaps[0] < 450, `the first repeat after ${gaps[0]} ms`);
  const rest = gaps.slice(1).sort((a, b) => a - b);
  const middle = rest[Math.floor(rest.length / 2)];
  assert.ok(middle > 50 && middle < 60, `repeats ${middle} ms apart`);
  assert.ok(step('Lhold').events.every((e) => !e.repeat), 'no key is marked as a repeat');
});

test('the trace: Backspace outside a word comes as a real key, also while the box holds a finished word', () => {
  const realOnText = (s) => {
    let box = NBSP;
    let n = 0;
    for (const e of s.events) {
      if (e.kind === 'set' || (e.kind === 'input' && e.box === 'box')) box = e.value;
      if (e.kind === 'keydown' && e.key === 'Backspace' && e.keyCode === 8 && box !== NBSP) n += 1;
    }
    return n;
  };
  assert.equal(realOnText(step('L2')), 8);
  assert.equal(realOnText(step('Lcaret')), 3);
  assert.equal(realOnText(step('L4')), 0);
  // Inside a word it comes as a shorter composition instead.
  const shorter = step('L3').events.filter((e) => e.kind === 'input' && e.isComposing && e.diff.back === 1 && e.diff.text === '');
  assert.equal(shorter.length, 15);
});

test('the trace: an emoji comes as one inserted character, after a key with code 0 and no name', () => {
  const events = step('L6').events;
  const inputs = events.filter((e) => e.kind === 'input');
  assert.equal(inputs.length, 1);
  assert.equal(inputs[0].inputType, 'insertText');
  assert.equal(inputs[0].len, 1);
  assert.deepEqual(inputs[0].caret, [3, 3], 'one character of two UTF-16 units after the filler');
  assert.ok(events.some((e) => e.kind === 'keydown' && e.keyCode === 0 && e.key === 'Unidentified'));
});

test('the trace: voice typing rewrites the end when it finishes, Enter is a real key, the keyboard closes on a turn', () => {
  const last = step('L7').events.filter((e) => e.kind === 'input').at(-1);
  assert.deepEqual([last.diff.back, [...last.diff.text].length], [10, 13]);
  assert.ok(step('L5').events.some((e) => e.kind === 'keydown' && e.key === 'Enter' && e.keyCode === 13));
  const view = step('Lview').events.filter((e) => e.kind === 'keyboard' || e.kind === 'turned').map((e) => e.kind === 'keyboard' ? e.open : e.to);
  assert.deepEqual(view, [true, 'portrait-secondary', false, 'landscape-primary', true, 'landscape-primary', false, 'portrait-primary', true]);
});

// ---- What changed in the box ------------------------------------------------

/** A small seeded generator of our own, so a failing case can be run again exactly. */
function random(seed) {
  let s = seed >>> 0;
  return () => {
    s = (s + 0x6D2B79F5) >>> 0;
    let t = s;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

const SEGMENTS = new Intl.Segmenter('en', { granularity: 'grapheme' });
/** The code point places where a whole character starts, and the end. */
function boundaries(text) {
  const units = new Set([...SEGMENTS.segment(text)].map((s) => s.index));
  units.add(text.length);
  const out = new Set();
  let unit = 0;
  const list = [...text];
  for (let i = 0; i <= list.length; i += 1) {
    if (units.has(unit)) out.add(i);
    if (i < list.length) unit += list[i].length;
  }
  return out;
}

/** The box after N backspaces, then the text, counted in code points. */
const applied = (before, { back, text }) => {
  const list = [...before];
  return list.slice(0, list.length - back).join('') + text;
};

test('the filler is the no-break space, and the tail is kept to 200, trimmed to 100', () => {
  assert.equal(FILLER, NBSP);
  assert.equal(TAIL_MOST, 200);
  assert.equal(TAIL_KEEP, 100);
});

test('typedDiff gives the design\'s four examples', () => {
  assert.deepEqual(typedDiff(FILLER, FILLER + 'a'), { back: 0, text: 'a' });
  assert.deepEqual(typedDiff(FILLER + 'teh', FILLER + 'the '), { back: 2, text: 'he ' });
  assert.deepEqual(typedDiff(FILLER, ''), { back: 1, text: '' });
  assert.deepEqual(typedDiff(FILLER, FILLER + 'hello '), { back: 0, text: 'hello ' });
});

test('typedDiff never splits a pair, a joined mark or an emoji', () => {
  assert.deepEqual(typedDiff('a\u{1F600}', 'a\u{1F603}'), { back: 1, text: '\u{1F603}' });
  assert.deepEqual(typedDiff('e\u{301}', 'e\u{300}'), { back: 2, text: 'e\u{300}' });
  assert.deepEqual(typedDiff('x\u{1F469}\u{200D}\u{1F4BB}', 'x\u{1F469}\u{200D}\u{1F52C}'), { back: 3, text: '\u{1F469}\u{200D}\u{1F52C}' });
  assert.deepEqual(typedDiff('x\u{1F44D}', 'x\u{1F44D}\u{1F3FD}'), { back: 1, text: '\u{1F44D}\u{1F3FD}' });
  assert.deepEqual(typedDiff('x\u{1F1E9}\u{1F1EA}', 'x\u{1F1E9}\u{1F1F0}'), { back: 2, text: '\u{1F1E9}\u{1F1F0}' });
  assert.deepEqual(typedDiff('n\u{303}a', 'n\u{303}'), { back: 1, text: '' });
});

test('typedDiff on an emptied box takes back every character, the filler too; no change is nothing', () => {
  assert.deepEqual(typedDiff(FILLER + 'abc', ''), { back: 4, text: '' });
  assert.deepEqual(typedDiff(FILLER + 'abc', FILLER + 'abc'), { back: 0, text: '' });
  assert.deepEqual(typedDiff('', ''), { back: 0, text: '' });
});

test('typedDiff, as a property: N backspaces, then the text, rebuild any edit, and never cut a whole character', () => {
  const PIECES = ['a', 'b', 'c', ' ', '1', 'e\u{301}', 'n\u{303}', '\u{1F600}', '\u{1F603}', '\u{1F469}\u{200D}\u{1F4BB}',
    '\u{1F44D}', '\u{1F44D}\u{1F3FD}', '\u{1F1E9}\u{1F1EA}', '\u{1F1E9}\u{1F1F0}', DOT];
  const MARKS = ['\u{301}', '\u{300}', '\u{1F3FD}', '\u{200D}\u{1F4BB}', '\u{FE0F}'];
  const next = random(2);
  const pick = (list) => list[Math.floor(next() * list.length)];
  const word = (n) => Array.from({ length: n }, () => pick(PIECES));
  for (let i = 0; i < 3000; i += 1) {
    const start = word(Math.floor(next() * 12));
    const keep = start.slice(0, Math.floor(next() * (start.length + 1)));
    const end = next() < 0.3 && keep.length ? [...keep.slice(0, -1), keep.at(-1) + pick(MARKS)] : keep;
    const before = (next() < 0.5 ? FILLER : '') + start.join('');
    const after = (before.startsWith(FILLER) && next() < 0.9 ? FILLER : '') + [...end, ...word(Math.floor(next() * 5))].join('');
    const d = typedDiff(before, after);
    const where = `case ${i}: ${JSON.stringify(before)} to ${JSON.stringify(after)}`;
    assert.equal(applied(before, d), after, where);
    const cut = [...before].length - d.back;
    assert.ok(boundaries(before).has(cut) && boundaries(after).has(cut), `cut at a whole character, ${where}`);
  }
});

test('typedParts splits a text into runs of text and the Enter and Tab keys', () => {
  assert.deepEqual(typedParts('ab\ncd\te'), [{ text: 'ab' }, { key: 'Enter' }, { text: 'cd' }, { key: 'Tab' }, { text: 'e' }]);
  assert.deepEqual(typedParts('a\r\nb'), [{ text: 'a' }, { key: 'Enter' }, { text: 'b' }], 'a CR and LF together are one Enter');
  assert.deepEqual(typedParts('\r\r\n\n'), [{ key: 'Enter' }, { key: 'Enter' }, { key: 'Enter' }]);
  assert.deepEqual(typedParts('\u{1F600} x'), [{ text: '\u{1F600} x' }]);
  assert.deepEqual(typedParts(''), []);
});

test('tailAfter trims a tail past 200 to its last 100, cut at a space, and only when no word is being composed', () => {
  assert.equal(tailAfter('a'.repeat(200), false), 'a'.repeat(200));
  assert.equal(tailAfter('a'.repeat(201), false), 'a'.repeat(100));
  const spaced = `${'x'.repeat(150)} ${'y'.repeat(60)}`;
  assert.equal(tailAfter(spaced, false), 'y'.repeat(60));
  assert.equal(tailAfter(spaced, true), spaced, 'not while a word is being composed');
  assert.equal(tailAfter('\u{1F600}'.repeat(201), false), '\u{1F600}'.repeat(100), 'counted in code points');
  // With no space, the cut moves on to where a whole character starts: here the last 100 code
  // points would start inside a thumb and its skin tone.
  const thumbs = `${'\u{1F44D}\u{1F3FD}'.repeat(100)}a`;
  assert.equal(tailAfter(thumbs, false), `${'\u{1F44D}\u{1F3FD}'.repeat(49)}a`);
  // A space with a joined mark is not a place to cut either.
  const marked = `${'x'.repeat(150)} \u{301}${'y'.repeat(60)}`;
  assert.equal(tailAfter(marked, false), 'y'.repeat(60));
});

// ---- Real keys, the box set, one event at a time ----------------------------

const down = (key, keyCode, more = {}) => ({ type: 'keydown', key, keyCode, isComposing: false, at: 0, ...more });
const typed = (value, isComposing = false) => ({ type: 'input', value, isComposing });
const at = (box, more = {}) => ({ ...TYPED_START, box, ...more });

test('the limits and the real keys are the design\'s', () => {
  assert.equal(BACK_MOST, 200);
  assert.equal(ENTER_JOIN_MS, 100);
  assert.deepEqual([...REAL_KEYS].sort(), ['ArrowDown', 'ArrowLeft', 'ArrowRight', 'ArrowUp', 'Backspace', 'Delete',
    'End', 'Enter', 'Escape', 'Home', 'PageDown', 'PageUp', 'Tab']);
  assert.deepEqual(TYPED_START, { box: FILLER, composing: false, pending: null, floor: null, soft: false, enterAt: null });
  assert.equal(TYPED_NOTES.too_much, 'The phone\'s keyboard changed too much at once. Check the text on the PC.');
});

test('tailOf is the box without its filler', () => {
  assert.equal(tailOf(FILLER), '');
  assert.equal(tailOf(`${FILLER}ab`), 'ab');
  assert.equal(tailOf('ab'), 'ab');
  assert.equal(tailOf(''), '');
});

test('realKey: a named key, not key code 229, no word being composed; Backspace only on an empty tail', () => {
  assert.equal(realKey(down('Enter', 13), at(FILLER)), 'Enter');
  assert.equal(realKey(down('Enter', 13), at(`${FILLER}abc`)), 'Enter');
  assert.equal(realKey(down('ArrowLeft', 37), at(`${FILLER}abc`)), 'ArrowLeft');
  assert.equal(realKey(down('Backspace', 8), at(FILLER)), 'Backspace');
  assert.equal(realKey(down('Backspace', 8), at('')), 'Backspace');
  assert.equal(realKey(down('Backspace', 8), at(`${FILLER}teh `)), null, 'left to the box while the tail holds text');
  assert.equal(realKey(down('Enter', 229), at(FILLER)), null);
  assert.equal(realKey(down('Enter', 13, { isComposing: true }), at(FILLER)), null);
  assert.equal(realKey(down('Enter', 13), at(FILLER, { composing: true })), null);
  assert.equal(realKey(down('Unidentified', 0), at(FILLER)), null);
  assert.equal(realKey(down('Unidentified', 229), at(FILLER)), null);
  assert.equal(realKey(down('a', 65), at(FILLER)), null, 'printable keys come through input');
  assert.equal(realKey(down('F5', 116), at(FILLER)), null);
});

test('writeBox sets the box now, or, while a word is being composed, keeps it for compositionend', () => {
  assert.deepEqual(writeBox(at(`${FILLER}ab`), FILLER), { state: at(FILLER), set: FILLER });
  const held = writeBox(at(`${FILLER}ab`, { composing: true }), FILLER);
  assert.deepEqual(held, { state: at(`${FILLER}ab`, { composing: true, pending: FILLER, floor: 3 }), set: null });
  const end = typedStep(held.state, { type: 'compositionend' });
  assert.equal(end.set, FILLER);
  assert.deepEqual(end.state, at(FILLER));
});

test('typedStep: typing sends what changed; the box keeps its filler and its tail', () => {
  let r = typedStep(TYPED_START, typed(`${FILLER}a`));
  assert.deepEqual(r.out, [{ type: 'text', back: 0, text: 'a' }]);
  assert.equal(r.set, null);
  assert.equal(r.stop, false);
  r = typedStep(at(`${FILLER}teh`), typed(`${FILLER}the `));
  assert.deepEqual(r.out, [{ type: 'text', back: 2, text: 'he ' }]);
  assert.deepEqual(typedStep(at(`${FILLER}ab`), typed(`${FILLER}ab`)).out, [], 'no change sends nothing');
  // The keyboard deleted the filler: one Backspace goes, and the filler is put back at once.
  r = typedStep(TYPED_START, typed(''));
  assert.deepEqual([r.out, r.set], [[{ type: 'text', back: 1, text: '' }], FILLER]);
  // It replaced the whole box: the filler is put back in front of the new text.
  r = typedStep(at(`${FILLER}teh`), typed('the'));
  assert.deepEqual([r.out, r.set], [[{ type: 'text', back: 4, text: 'the' }], `${FILLER}the`]);
});

test('typedStep: a tail past 200 is trimmed, and only once no word is being composed', () => {
  const long = `${FILLER}${'ab '.repeat(66)}cd`;
  let r = typedStep(at(long), typed(`${long}e`));
  assert.deepEqual(r.out, [{ type: 'text', back: 0, text: 'e' }]);
  assert.equal(r.set, `${FILLER}${'ab '.repeat(32)}cde`);
  r = typedStep(at(long, { composing: true }), typed(`${long}e`, true));
  assert.equal(r.set, null);
  r = typedStep(r.state, { type: 'compositionend' });
  assert.equal(r.set, `${FILLER}${'ab '.repeat(32)}cde`);
});

test('typedStep: a back over 200 is not sent; only the text goes, the tail is emptied and a note shows', () => {
  const full = `${FILLER}${'x'.repeat(200)}`;
  let r = typedStep(at(full), typed('yes'));
  assert.deepEqual([r.out, r.set, r.note], [[{ type: 'text', back: 0, text: 'yes' }], FILLER, 'too_much']);
  // Exactly 200 still goes.
  r = typedStep(at(`${FILLER}${'x'.repeat(199)}`), typed('yes'));
  assert.deepEqual([r.out, r.note], [[{ type: 'text', back: 200, text: 'yes' }], null]);
  // While a word is being composed the tail is emptied at compositionend.
  r = typedStep(at(full, { composing: true }), typed('yes', true));
  assert.deepEqual([r.set, r.note, r.state.pending], [null, 'too_much', FILLER]);
  assert.equal(typedStep(r.state, { type: 'compositionend' }).set, FILLER);
});

/** A key tap as typedStep gives it: an item of the sender's own vocabulary. */
const keyTapOut = (key) => ({ type: 'key', key, action: 'tap', count: 1 });

test('typedStep: a real key is stopped and sent as a tap, and every real key but Backspace empties the tail', () => {
  let r = typedStep(at(`${FILLER}abc`), down('Enter', 13, { at: 50 }));
  assert.deepEqual([r.out, r.set, r.stop], [[keyTapOut('Enter')], FILLER, true]);
  r = typedStep(at(`${FILLER}abc`), down('ArrowUp', 38));
  assert.deepEqual([r.out, r.set, r.stop], [[keyTapOut('ArrowUp')], FILLER, true]);
  r = typedStep(TYPED_START, down('Backspace', 8));
  assert.deepEqual([r.out, r.set, r.stop], [[keyTapOut('Backspace')], null, true]);
  // While the tail holds text Backspace is left to the box, and its input sends it.
  r = typedStep(at(`${FILLER}teh `), down('Backspace', 8));
  assert.deepEqual([r.out, r.set, r.stop], [[], null, false]);
  r = typedStep(r.state, typed(`${FILLER}teh`));
  assert.deepEqual(r.out, [{ type: 'text', back: 1, text: '' }]);
  // Key code 229 and a key during a composition are not real keys.
  for (const ev of [down('Enter', 229), down('Enter', 13, { isComposing: true }), down('Unidentified', 0)]) {
    r = typedStep(TYPED_START, ev);
    assert.deepEqual([r.out, r.stop], [[], false]);
  }
});

test('typedStep: an Enter from beforeinput is sent once, joined to a keydown Enter within 100 ms', () => {
  const enter = (ms, inputType = 'insertLineBreak') => ({ type: 'beforeinput', inputType, isComposing: false, at: ms });
  let r = typedStep(at(`${FILLER}ab`), enter(10, 'insertParagraph'));
  assert.deepEqual([r.out, r.set, r.stop], [[keyTapOut('Enter')], FILLER, true]);
  r = typedStep(TYPED_START, down('Enter', 13, { at: 1000 }));
  const joined = typedStep(r.state, enter(1100));
  assert.deepEqual([joined.out, joined.stop], [[], true]);
  const again = typedStep(r.state, enter(1101));
  assert.deepEqual(again.out, [keyTapOut('Enter')]);
  // Only a keydown Enter opens the window, and it covers one beforeinput at most: a held Enter
  // that comes as beforeinput alone, about 55 ms apart, sends every one.
  let s = TYPED_START;
  const sent = [];
  for (const ms of [0, 55, 110, 165]) {
    r = typedStep(s, enter(ms));
    sent.push(r.out.length);
    s = r.state;
  }
  assert.deepEqual(sent, [1, 1, 1, 1]);
  r = typedStep(TYPED_START, down('Enter', 13, { at: 2000 }));
  r = typedStep(r.state, enter(2030));
  assert.deepEqual(r.out, [], 'joined to the keydown');
  r = typedStep(r.state, enter(2060));
  assert.deepEqual(r.out, [keyTapOut('Enter')], 'a second beforeinput is a press of its own');
  // Other input is left to the box.
  r = typedStep(TYPED_START, { type: 'beforeinput', inputType: 'insertText', isComposing: false, at: 5 });
  assert.deepEqual([r.out, r.set, r.stop], [[], null, false]);
});

test('typedStep: emptying the tail waits while a word is being composed; other events change nothing', () => {
  let r = typedStep(at(`${FILLER}ab`), { type: 'empty' });
  assert.deepEqual([r.out, r.set], [[], FILLER]);
  r = typedStep(TYPED_START, { type: 'compositionstart' });
  assert.equal(r.state.composing, true);
  r = typedStep(r.state, typed(`${FILLER}h`, true));
  r = typedStep(r.state, { type: 'empty' });
  assert.equal(r.set, null);
  r = typedStep(r.state, typed(`${FILLER}hi`, true));
  assert.deepEqual([r.out, r.set], [[{ type: 'text', back: 0, text: 'i' }], null]);
  r = typedStep(r.state, { type: 'compositionend' });
  assert.deepEqual([r.set, r.state], [FILLER, TYPED_START]);
  // The filler lost during a composition comes back at its end, with the tail as it is then.
  r = typedStep(at(`${FILLER}ab`, { composing: true }), typed('xy', true));
  assert.equal(r.set, null);
  r = typedStep(r.state, typed('xyz', true));
  r = typedStep(r.state, { type: 'compositionend' });
  assert.equal(r.set, `${FILLER}xyz`);
  for (const ev of [{ type: 'keyup' }, { type: 'compositionupdate' }, {}, null]) {
    r = typedStep(at(`${FILLER}ab`), ev);
    assert.deepEqual([r.state, r.out, r.set, r.stop, r.note], [at(`${FILLER}ab`), [], null, false, null]);
  }
});

test('typedStep: a paste into the box is stopped and handed on whole for the paste check, and the tail is emptied', () => {
  const paste = (inputType, data) => ({ type: 'beforeinput', inputType, data, isComposing: false, at: 0 });
  let r = typedStep(at(`${FILLER}ab`), paste('insertFromPaste', 'one\ntwo'));
  assert.deepEqual([r.out, r.stop, r.set], [[{ type: 'paste', text: 'one\ntwo' }], true, FILLER]);
  for (const kind of ['insertFromPasteAsQuotation', 'insertFromDrop', 'insertFromYank']) {
    assert.deepEqual(typedStep(TYPED_START, paste(kind, 'x')).out, [{ type: 'paste', text: 'x' }], kind);
  }
  // Nothing the page can read: stopped all the same, and nothing goes.
  r = typedStep(at(`${FILLER}ab`), paste('insertFromPaste', null));
  assert.deepEqual([r.out, r.stop, r.set], [[], true, FILLER]);
});

test('typedStep: an input that says no word is being composed ends one the page thought was running', () => {
  // An input marked composing with no compositionstart, then the keyboard's real Backspace.
  let r = typedStep(TYPED_START, typed(`${FILLER}h`, true));
  assert.equal(r.state.composing, true);
  assert.equal(typedStep(r.state, down('Backspace', 8)).stop, false, 'left to the box while composing');
  r = typedStep(r.state, typed(FILLER));
  assert.deepEqual([r.out, r.state.composing], [[{ type: 'text', back: 1, text: '' }], false]);
  r = typedStep(r.state, typed(''));
  assert.deepEqual([r.out, r.set], [[{ type: 'text', back: 1, text: '' }], FILLER], 'the filler comes back at once');
  assert.deepEqual(typedStep(r.state, down('Backspace', 8)).out, [keyTapOut('Backspace')], 'and the next Backspace is a real key');
  // A compositionend that never came: the set that waited for it is made by the next input.
  r = composed('teh');
  r = typedStep(r.state, { type: 'empty' });
  r = typedStep(r.state, typed(`${FILLER}teh `));
  assert.deepEqual([r.out, r.set, r.state], [[{ type: 'text', back: 0, text: ' ' }], FILLER, TYPED_START]);
});

/** A word composed key by key: compositionstart, then each letter as an input that grows it. */
function composed(word, from = TYPED_START) {
  let r = typedStep(from, { type: 'compositionstart' });
  for (let i = 1; i <= word.length; i += 1) r = typedStep(r.state, typed(`${FILLER}${word.slice(0, i)}`, true));
  return r;
}

test('typedStep: once the tail is emptied mid-word, nothing of the box before that point is sent again', () => {
  // A click from the phone moved the PC's caret while "teh" was still being composed.
  let r = composed('teh');
  r = typedStep(r.state, { type: 'empty' });
  assert.deepEqual([r.set, r.state.floor], [null, 4]);
  // The keyboard rewrites the word it is still composing: no Backspace lands at the new caret.
  r = typedStep(r.state, typed(`${FILLER}the`, true));
  assert.deepEqual(r.out, []);
  // Letters typed on after the click go to the new caret, and only they.
  r = typedStep(r.state, typed(`${FILLER}thex`, true));
  assert.deepEqual(r.out, [{ type: 'text', back: 0, text: 'x' }]);
  r = typedStep(r.state, typed(`${FILLER}the`, true));
  assert.deepEqual(r.out, [{ type: 'text', back: 1, text: '' }]);
  // A Backspace into the old word, and letters again: still nothing before the floor.
  r = typedStep(r.state, typed(`${FILLER}th`, true));
  assert.deepEqual(r.out, []);
  r = typedStep(r.state, typed(`${FILLER}thab`, true));
  assert.deepEqual(r.out, [{ type: 'text', back: 0, text: 'b' }]);
  r = typedStep(r.state, { type: 'compositionend' });
  assert.deepEqual([r.set, r.state], [FILLER, TYPED_START]);

  // An Enter while a word is being composed: the keyboard's late fix can't backspace across it.
  r = composed('teh');
  r = typedStep(r.state, { type: 'beforeinput', inputType: 'insertLineBreak', isComposing: true, at: 10 });
  assert.deepEqual([r.out, r.stop, r.set], [[keyTapOut('Enter')], true, null]);
  r = typedStep(r.state, typed(`${FILLER}the`, true));
  assert.deepEqual(r.out, [], 'no Backspace goes across the Enter');
  r = typedStep(r.state, typed(`${FILLER}the `, true));
  assert.deepEqual(r.out, [{ type: 'text', back: 0, text: ' ' }], 'only what grew past the floor');
  r = typedStep(r.state, { type: 'compositionend' });
  assert.equal(r.set, FILLER);
});

test('typedStep: a floor a modifier\'s use set goes down with the word, so a letter typed again is sent; a click\'s floor stays', () => {
  // Ctrl locked: a, then b, each a chord the PC never typed, each emptying the tail mid-word.
  let r = typedStep(TYPED_START, { type: 'compositionstart' });
  r = typedStep(r.state, typed(`${FILLER}a`, true));
  assert.deepEqual(r.out, [{ type: 'text', back: 0, text: 'a' }]);
  r = typedStep(r.state, { type: 'empty', use: true });
  r = typedStep(r.state, typed(`${FILLER}ab`, true));
  assert.deepEqual(r.out, [{ type: 'text', back: 0, text: 'b' }]);
  r = typedStep(r.state, { type: 'empty', use: true });
  assert.deepEqual([r.set, r.state.floor, r.state.soft], [null, 3, true]);
  // A Backspace into the word sends nothing, since the PC never typed it as text, and the floor
  // goes down with the word. The letter typed in its place is sent.
  r = typedStep(r.state, typed(`${FILLER}a`, true));
  assert.deepEqual([r.out, r.state.floor], [[], 2]);
  r = typedStep(r.state, typed(`${FILLER}ac`, true));
  assert.deepEqual(r.out, [{ type: 'text', back: 0, text: 'c' }]);
  r = typedStep(r.state, { type: 'empty', use: true });
  r = typedStep(r.state, typed(`${FILLER}acd`, true));
  assert.deepEqual(r.out, [{ type: 'text', back: 0, text: 'd' }]);
  r = typedStep(r.state, { type: 'compositionend' });
  assert.deepEqual([r.set, r.state], [FILLER, TYPED_START]);
  // A click's floor, also one over a use's, stays where it is: nothing before it is sent again.
  r = composed('ab');
  r = typedStep(r.state, { type: 'empty', use: true });
  r = typedStep(r.state, { type: 'empty' });
  assert.deepEqual([r.state.floor, r.state.soft], [3, false]);
  r = typedStep(r.state, typed(`${FILLER}a`, true));
  r = typedStep(r.state, typed(`${FILLER}ac`, true));
  assert.deepEqual([r.out, r.state.floor], [[], 3]);
  // Outside a word a use's empty sets the box at once, as any empty does.
  r = typedStep(at(`${FILLER}ab`), { type: 'empty', use: true });
  assert.deepEqual([r.set, r.state], [FILLER, TYPED_START]);
});

// ---- The password box (full access, build step 3) ---------------------------
// Part P of the step's plan: on Windows' own screens the typing box is a password box that sends
// each character as it is typed and keeps nothing. The texts here are made up for the test.

/** The password box driven as the page drives it: the box on the page, its state, and what goes out. */
class SecretBox {
  constructor() {
    this.state = TYPED_START;
    this.value = FILLER;
    this.out = [];
  }

  step(ev) {
    const r = secretStep(deepFreeze(this.state), ev);
    this.state = r.state;
    if (r.set !== null) this.value = r.set;
    this.out.push(...r.out);
    return r;
  }

  /** The keyboard puts `value` in the box. */
  input(value, inputType = 'insertText', isComposing = false) {
    this.value = value;
    return this.step({ type: 'input', value, isComposing, inputType });
  }

  /** Nothing typed is left, on the page or in the state. */
  empty(what) {
    assert.deepEqual([this.value, this.state.box, this.state.pending], [FILLER, FILLER, null], what);
  }
}

test('secretStep: each character goes as it is typed, and nothing of it stays', () => {
  const box = new SecretBox();
  // Android's keyboard: a keydown with key code 229 and no name, then the change.
  for (const c of 'q7Z') {
    const key = box.step(down('Unidentified', 229));
    assert.deepEqual([key.out, key.stop], [[], false]);
    const r = box.input(`${box.value}${c}`);
    assert.deepEqual(r.out, [{ type: 'text', back: 0, text: c }]);
    box.empty(`after ${c}`);
  }
  // The same character twice is two characters.
  box.input(`${box.value}Z`);
  assert.deepEqual(box.out.map((item) => item.text).join(''), 'q7ZZ');
});

test('secretStep: Backspace and Enter work, named or with key code 229', () => {
  // Backspace as a real key: stopped, and one tap.
  let box = new SecretBox();
  let r = box.step(down('Backspace', 8));
  assert.deepEqual([r.out, r.stop], [[keyTapOut('Backspace')], true]);
  box.empty('a real Backspace');
  // With key code 229 the keyboard takes the filler away: one Backspace, and the filler is back.
  box = new SecretBox();
  assert.equal(box.step(down('Unidentified', 229)).stop, false);
  box.step({ type: 'beforeinput', inputType: 'deleteContentBackward', data: null, at: 0 });
  r = box.input('', 'deleteContentBackward');
  assert.deepEqual(r.out, [{ type: 'text', back: 1, text: '' }]);
  box.empty('a Backspace with no name');
  // Enter as a real key; from beforeinput; and both for one press.
  box = new SecretBox();
  r = box.step(down('Enter', 13, { at: 1000 }));
  assert.deepEqual([r.out, r.stop], [[keyTapOut('Enter')], true]);
  r = box.step({ type: 'beforeinput', inputType: 'insertLineBreak', data: null, at: 1020 });
  assert.deepEqual([r.out, r.stop], [[], true]);
  r = box.step({ type: 'beforeinput', inputType: 'insertLineBreak', data: null, at: 3000 });
  assert.deepEqual([r.out, r.stop], [[keyTapOut('Enter')], true]);
  box.empty('Enter');
});

test('secretStep: a keyboard that composes all the same is sent letter by letter, and the box is emptied at the end', () => {
  const box = new SecretBox();
  box.step({ type: 'compositionstart' });
  assert.deepEqual(box.input(`${FILLER}a`, 'insertCompositionText', true).out, [{ type: 'text', back: 0, text: 'a' }]);
  const r = box.input(`${FILLER}ab`, 'insertCompositionText', true);
  // Never set while a word is being composed: the keyboard would type it again.
  assert.deepEqual([r.out, r.set], [[{ type: 'text', back: 0, text: 'b' }], null]);
  // A Backspace inside the word takes one back.
  assert.deepEqual(box.input(`${FILLER}a`, 'deleteCompositionText', true).out, [{ type: 'text', back: 1, text: '' }]);
  const end = box.step({ type: 'compositionend' });
  assert.deepEqual([end.out, end.set], [[], FILLER]);
  box.empty('the composition ended');
  // Ended by an input that says so, with no compositionend.
  box.step({ type: 'compositionstart' });
  box.input(`${FILLER}c`, 'insertCompositionText', true);
  assert.deepEqual(box.input(`${FILLER}c`, 'insertText', false).out, []);
  box.empty('an input ended it');
  // Enter inside the word: it goes, and nothing of the word is sent again.
  box.step({ type: 'compositionstart' });
  box.input(`${FILLER}d`, 'insertCompositionText', true);
  assert.deepEqual(box.step({ type: 'beforeinput', inputType: 'insertLineBreak', data: null, at: 9000 }).out, [keyTapOut('Enter')]);
  assert.deepEqual(box.step({ type: 'compositionend' }).out, []);
  box.empty('Enter');
});

test('secretStep: what nobody typed is not sent: a password filled in by the browser is thrown away', () => {
  for (const inputType of [undefined, '', null, 'insertReplacementText']) {
    const box = new SecretBox();
    box.value = 'filled in';
    const r = box.step({ type: 'input', value: box.value, isComposing: false, inputType });
    assert.deepEqual([r.out, r.set], [[], FILLER], String(inputType));
    box.empty(String(inputType));
  }
  // Nor is what an undo or a redo brings back (a shake of the phone, a menu's item): it was typed
  // before, or never by the owner.
  for (const inputType of ['historyUndo', 'historyRedo']) {
    for (const value of ['brought back', `${FILLER}b`, FILLER.slice(0, -1)]) {
      const box = new SecretBox();
      box.value = value;
      const r = box.step({ type: 'input', value, isComposing: false, inputType });
      assert.deepEqual([r.out, r.set], [[], FILLER], `${inputType} ${value.length}`);
      box.empty(inputType);
    }
  }
  // A paste goes through the paste check, as in the other box, and is not kept.
  const box = new SecretBox();
  const r = box.step({ type: 'beforeinput', inputType: 'insertFromPaste', data: 'pasted', at: 0 });
  assert.deepEqual([r.out, r.stop], [[{ type: 'paste', text: 'pasted' }], true]);
  box.empty('a paste');
});

// ---- Proof 2's Live steps, replayed -----------------------------------------

/**
 * A step replayed through typedStep, with the PC rebuilt from what was sent. The PC starts with
 * text of its own, so a Backspace past the step's start is counted, not lost. After every event
 * the end of the PC's text must be the box's tail: the box and the PC stay the same.
 */
function replay(s, map = (t) => t) {
  let state = TYPED_START;
  let box = FILLER;
  const pc = { text: [], past: 0, backs: 0, keys: [], mark: 0 };
  const backspace = (n) => {
    for (let i = 0; i < n; i += 1) {
      pc.backs += 1;
      if (pc.text.length) pc.text.pop();
      else pc.past += 1;
    }
    pc.mark = Math.min(pc.mark, pc.text.length);
  };
  const sets = [];
  const keys = [];
  const inputs = [];
  const problems = [];
  for (const { e, ev } of liveEvents(s, map)) {
    const before = box;
    const r = typedStep(state, ev);
    for (const item of r.out) {
      if (item.type === 'text') {
        backspace(item.back);
        pc.text.push(...item.text);
      } else if (item.key === 'Backspace') backspace(item.count);
      else {
        pc.keys.push(item.key);
        if (item.key === 'Enter') pc.text.push('\n');
      }
    }
    if (ev.type === 'input') {
      box = ev.value;
      inputs.push({ e, before, value: box, out: r.out });
    }
    if (r.set !== null) {
      if (r.state.composing) problems.push(`${e.at}: a set while a word is being composed`);
      sets.push(r.set);
      box = r.set;
      pc.mark = pc.text.length - [...tailOf(box)].length;
    }
    if (ev.type === 'keydown') keys.push({ e, tail: tailOf(before), stop: r.stop });
    if (ev.type === 'beforeinput' && r.stop !== e.stopped) problems.push(`${e.at}: beforeinput stopped ${r.stop}`);
    if (pc.text.slice(pc.mark).join('') !== tailOf(box)) problems.push(`${e.at}: the PC's end is not the box's tail`);
    state = r.state;
  }
  return { pc, box, sets, keys, inputs, problems, rebuilt: pc.text.slice(pc.mark).join('') };
}

const doneOf = (s) => s.events.find((e) => e.kind === 'done').value;
const probeSets = (s) => s.events.filter((e) => e.kind === 'set' && e.why !== 'start').map((e) => e.value);

test('every Live step of the trace rebuilds to the text its box ended with, not the phrase asked for', () => {
  assert.equal(LIVE.length, 12);
  for (const s of LIVE) {
    const r = replay(s);
    assert.deepEqual(r.problems, [], s.id);
    assert.equal(r.box, doneOf(s), `${s.id}: the box as the trace left it`);
    assert.equal(r.rebuilt, tailOf(doneOf(s)), `${s.id}: rebuilt`);
    assert.deepEqual(r.sets, probeSets(s), `${s.id}: the box is set where the probe set it, and nowhere else`);
  }
  // The lines marked no, rebuilt as the box ended, not as the phrase.
  const rebuilt = Object.fromEntries(LIVE.map((s) => [s.id, replay(s).rebuilt]));
  assert.equal(rebuilt.L1, `The quick brown fox 123${DOT}${DOT}`);
  assert.equal(rebuilt.L2, `teh ${DOT.repeat(3)}`);
  assert.equal(rebuilt.L3, 'hello world ');
  assert.equal(rebuilt.L7, DOT.repeat(26));
  assert.equal(rebuilt.Lcaret, `hello${DOT}${DOT}`);
  assert.equal(rebuilt.Lmid, `hel${DOT.repeat(9)}`);
});

test('the Live replay: Backspaces past the start, the Enter, and nothing sent where nothing was typed', () => {
  const count = (id) => {
    const { pc } = replay(step(id));
    return { backs: pc.backs, past: pc.past, keys: pc.keys };
  };
  assert.deepEqual(count('L3'), { backs: 28, past: 13, keys: [] });
  assert.deepEqual(count('L4'), { backs: 5, past: 5, keys: [] });
  assert.deepEqual(count('Lhold'), { backs: 30, past: 30, keys: [] });
  assert.deepEqual(count('L5'), { backs: 0, past: 0, keys: ['Enter'] });
  assert.deepEqual(count('L6'), { backs: 0, past: 0, keys: [] });
  for (const id of ['Ltap', 'Lview']) assert.deepEqual(count(id), { backs: 0, past: 0, keys: [] });
});

test('the Live replay stops each key as the probe did, but for Backspace while the tail held text', () => {
  const differ = LIVE.flatMap((s) => replay(s).keys
    .filter((k) => k.stop !== (k.e.sent !== null))
    .map((k) => ({ id: s.id, key: k.e.key, mine: k.stop, tail: k.tail !== '' })));
  assert.equal(differ.length, 11);
  assert.deepEqual(differ.filter((d) => d.id === 'L2').length, 8);
  assert.deepEqual(differ.filter((d) => d.id === 'Lcaret').length, 3);
  assert.ok(differ.every((d) => d.key === 'Backspace' && !d.mine && d.tail));
});

test('the Live replay finds the probe\'s own diff on every input but one, where the dots hide a rewrite', () => {
  const inputs = LIVE.flatMap((s) => replay(s).inputs.map((i) => ({ id: s.id, ...i })));
  assert.equal(inputs.length, 102);
  const other = inputs.filter((i) => {
    const mine = typedDiff(i.before, i.value);
    return mine.back !== i.e.diff.back || mine.text !== i.e.diff.text;
  });
  assert.deepEqual(other.map((i) => [i.id, i.e.at]), [['L7', 15856]]);
  const [last] = other;
  assert.equal(applied(last.before, last.e.diff), last.value, 'the probe\'s diff rebuilds the box');
  assert.equal(applied(last.before, typedDiff(last.before, last.value)), last.value, 'and so does this one');
});

test('in the whole trace no key code 229, key code 0 or key during a composition is taken as a real key', () => {
  let n = 0;
  for (const s of TRACE.steps) {
    for (const e of s.events.filter((x) => x.kind === 'keydown')) {
      if (e.keyCode === 229 || e.keyCode === 0 || e.isComposing) {
        n += 1;
        assert.equal(realKey({ ...e, type: 'keydown' }, TYPED_START), null, `${s.id} ${e.at}`);
      }
    }
  }
  assert.equal(n, 168, 'of the trace\'s 247 keydowns');
});

test('the Live steps with every dot a character of several code points: still rebuilt, never cut', () => {
  const WIDE = ['\u{1F44D}\u{1F3FD}', '\u{1F469}\u{200D}\u{1F4BB}', 'e\u{301}', '\u{1F1E9}\u{1F1EA}', '\u{1F600}'];
  const widen = (text) => [...text].map((c, i) => (c === DOT ? WIDE[i % WIDE.length] : c)).join('');
  for (const s of LIVE) {
    const r = replay(s, widen);
    assert.deepEqual(r.problems, [], s.id);
    assert.equal(r.rebuilt, tailOf(widen(doneOf(s))), `${s.id}: rebuilt`);
    for (const i of r.inputs) {
      for (const item of i.out) {
        const cut = [...i.before].length - item.back;
        assert.ok(boundaries(i.before).has(cut) && boundaries(i.value).has(cut), `${s.id} ${i.e.at}: cut at a whole character`);
      }
    }
  }
});

// ---- inp: the key names, the packet and the answer ----------------------------

/** The epoch written in a packet's bytes, or 1 when it is too short to hold one. */
const ownEpoch = (bytes) => (bytes.length >= 4 ? bytes[2] | (bytes[3] << 8) : 1);
const FULL_HD = Object.freeze({ w: 1920, h: 1080 });
const goodPacket = (why) => VECTORS.inp.packets.find((p) => p.why.startsWith(why)).reads;

test('the wire\'s numbers are the design\'s', () => {
  assert.deepEqual({ ...INP }, {
    PACKET: 2, ANSWER: 3, VERSION: 1, HEAD: 20, MOST: 1000, EVENTS: 64, HELD: 8, TEXT: 120, TAPS: 32, WHEEL: 1200,
    ANSWER_HEAD: 28, RECORDS: 8,
  });
  assert.ok(Object.isFrozen(INP));
});

test('the key names are the key table of the shared vectors, and only the four modifiers can be held', () => {
  const table = VECTORS.inp.keys;
  assert.equal(table.length, 32);
  assert.deepEqual(Object.keys(INP_KEYS).sort(), table.map((k) => k.name).sort());
  for (const k of table) assert.equal(INP_KEYS[k.name], k.code, k.name);
  assert.deepEqual(HELD_KEYS.map((name) => INP_KEYS[name]).sort((a, b) => a - b), [0x1d, 0x2a, 0x38, 0xdb]);
  assert.ok(Object.isFrozen(INP_KEYS) && Object.isFrozen(HELD_KEYS));
});

test('every good packet of the shared vectors: buildInp makes its bytes from its reads, and readInp reads them back', () => {
  const packets = VECTORS.inp.packets;
  assert.ok(packets.length >= 20);
  for (const p of packets) {
    const size = { w: p.w, h: p.h };
    const built = buildInp(p.reads, size);
    assert.ok(built instanceof Uint8Array, p.why);
    assert.equal(toHex(built), p.hex, p.why);
    assert.deepEqual(readInp(fromHex(p.hex), { epoch: p.reads.epoch, ...size }), { reads: p.reads }, p.why);
    // An ArrayBuffer, as a data channel gives it, reads the same.
    assert.deepEqual(readInp(fromHex(p.hex).buffer, { epoch: p.reads.epoch, ...size }), { reads: p.reads }, p.why);
  }
});

test('every bad packet of the shared vectors is refused by readInp for its own fault', () => {
  const bad = VECTORS.inp.badPackets;
  assert.ok(bad.length >= 40);
  for (const p of bad) {
    const bytes = fromHex(p.hex);
    assert.deepEqual(readInp(bytes, { epoch: ownEpoch(bytes), w: p.w, h: p.h }), { fault: p.fault }, p.why);
  }
  for (const fault of ['frame', 'header', 'place', 'keys', 'events', 'length']) assert.ok(bad.some((p) => p.fault === fault), fault);
});

test('a packet of another epoch is stale and never bad, whatever the rest holds; a frame fault stays one', () => {
  for (const p of [...VECTORS.inp.packets, ...VECTORS.inp.badPackets]) {
    const bytes = fromHex(p.hex);
    const own = ownEpoch(bytes);
    for (const epoch of [(own + 1) & 0xffff, (own + 0xffff) & 0xffff]) {
      const read = readInp(bytes, { epoch, w: p.w, h: p.h });
      assert.deepEqual(read, p.fault === 'frame' ? { fault: 'frame' } : { stale: true }, p.why);
    }
  }
  // A size change mid-drag: the old epoch's place is past the new, smaller picture.
  const old = buildInp({ ...goodPacket('a move only'), x: 1900, y: 1000 }, FULL_HD);
  assert.deepEqual(readInp(old, { epoch: 2, w: 1280, h: 720 }), { stale: true });
});

test('buildInp makes nothing the helper would refuse: off the picture, past a limit, a held key that is not a modifier, a character not allowed', () => {
  const tap = goodPacket('worked example 1');
  const thousand = goodPacket('exactly 1,000 bytes');
  const one = (event) => ({ ...goodPacket('the smallest packet'), next: 2, events: [event] });
  const refused = [
    ['x equal to w', { ...tap, x: 1920 }],
    ['y equal to h', { ...tap, y: 1080 }],
    ['a place without pos', { ...tap, pos: false }],
    ['a click below the picture', one({ kind: 'btn', button: 0, action: 1, x: 5, y: 1080 })],
    ['packet number 0', { ...tap, pkt: 0 }],
    ['next not above n', { ...tap, next: 2 }],
    ['button bit 3', { ...tap, buttons: 8 }],
    ['a held Backspace', { ...tap, keys: [0x0e] }],
    ['held keys out of order', { ...tap, keys: [0x2a, 0x1d] }],
    ['a held key twice', { ...tap, keys: [0x1d, 0x1d] }],
    ['nine held keys', { ...tap, keys: [0x01, 0x0e, 0x0f, 0x1c, 0x1d, 0x2a, 0x38, 0x39, 0xdb] }],
    ['a key down of Backspace', one({ kind: 'key', code: 0x0e, action: 1, count: 1 })],
    ['a tap of 33', one({ kind: 'key', code: 0x1c, action: 2, count: 33 })],
    ['a tap of a code not in the table', one({ kind: 'key', code: 0x02, action: 2, count: 1 })],
    ['a character key that is a surrogate', one({ kind: 'chr', unit: 0xd800 })],
    ['a character key that is a carriage return', one({ kind: 'chr', unit: 0x0d })],
    ['a wheel step of 1,201', one({ kind: 'whl', dx: 0, dy: 1201, x: 0, y: 0 })],
    ['a wheel step of nothing', one({ kind: 'whl', dx: 0, dy: 0, x: 0, y: 0 })],
    ['text of 0 bytes', one({ kind: 'txt', text: '' })],
    ['text of 121 bytes', one({ kind: 'txt', text: 'a'.repeat(121) })],
    ['text with a line feed', one({ kind: 'txt', text: 'a\nb' })],
    ['text with U+0085', one({ kind: 'txt', text: 'a\u{85}' })],
    ['text with a lone surrogate, which would go as U+FFFD', one({ kind: 'txt', text: 'a\uD800' })],
    ['an event of no known kind', one({ kind: 'zap' })],
    ['65 events', { ...goodPacket('the smallest packet'), next: 66, events: Array(65).fill({ kind: 'rel' }) }],
    ['1,001 bytes', { ...thousand, next: thousand.next + 1, events: [...thousand.events, { kind: 'rel' }] }],
    ['a place that is not a whole number', { ...tap, x: 1.5 }],
    ['a place below 0', { ...tap, x: -1 }],
    ['an epoch past 16 bits', { ...tap, epoch: 0x10000 }],
    ['events that are not a list', { ...tap, events: 'none' }],
  ];
  assert.ok(buildInp(tap, FULL_HD), 'the packet they are made from is good');
  for (const [why, reads] of refused) assert.equal(buildInp(reads, FULL_HD), null, why);
  assert.equal(buildInp(tap), null, 'no size');
  assert.equal(buildInp(tap, { w: 0, h: 0 }), null, 'a picture of nothing');
  assert.equal(buildInp(null, FULL_HD), null, 'no reads');
});

test('every answer of the shared vectors is read as its reads, from bytes or an ArrayBuffer; every bad one is refused', () => {
  const answers = VECTORS.inp.answers;
  assert.ok(answers.some((a) => a.maker === 'helper') && answers.some((a) => a.maker === 'hand'));
  for (const a of answers) {
    assert.deepEqual(readInpAnswer(fromHex(a.hex)), a.reads, a.why);
    assert.deepEqual(readInpAnswer(fromHex(a.hex).buffer), a.reads, a.why);
  }
  for (const a of VECTORS.inp.badAnswers) assert.equal(readInpAnswer(fromHex(a.hex)), null, a.why);
  for (const notBytes of [null, undefined, 'answer', [3, 1], {}]) assert.equal(readInpAnswer(notBytes), null);
});

test('the reasons by name: the helper\'s fourteen, and any other number, 3 among them, is any other refusal', () => {
  // 14 and 15 are full access's (build step 1): a release owed, and the wait after a return.
  assert.deepEqual({ ...INP_REASONS }, {
    1: 'grant', 2: 'cap', 4: 'admin', 5: 'desktop', 6: 'own', 7: 'nokey', 8: 'full', 9: 'mods', 10: 'aim', 11: 'nofocus',
    12: 'lock', 13: 'failed', 14: 'owed', 15: 'wait',
  });
  for (const n of [0, 3, 16, 255]) assert.equal(reasonOf(n), 'other', n);
  assert.equal(reasonOf(4), 'admin');
  assert.ok(Object.isFrozen(INP_REASONS));
});

// ---- inp: the sender ------------------------------------------------------------

/** An answer's bytes, as the helper writes them. Test data only. */
function answerBytes({ epoch = 1, ans, pkt = 0, done = 0, t = 0, proc = 0, buttons = 0, stuck = false, blocked = false, keys = [], refusals = [] }) {
  const out = new Uint8Array(28 + keys.length + 5 * refusals.length);
  const v = new DataView(out.buffer);
  [out[0], out[1]] = [3, 1];
  v.setUint16(2, epoch, true);
  v.setUint32(4, ans, true);
  v.setUint32(8, pkt, true);
  v.setUint32(12, done, true);
  v.setUint32(16, t, true);
  v.setUint16(20, proc, true);
  [out[22], out[23], out[24], out[25]] = [buttons, (stuck ? 2 : 0) | (blocked ? 4 : 0), keys.length, refusals.length];
  out.set(keys, 28);
  refusals.forEach(({ event, reason }, i) => {
    v.setUint32(28 + keys.length + 5 * i, event, true);
    out[28 + keys.length + 5 * i + 4] = reason;
  });
  return out;
}

/** Freezes a value and all it holds, so a reducer that changes what it was given throws. */
function deepFreeze(value) {
  if (value && typeof value === 'object' && !Object.isFrozen(value)) {
    Object.freeze(value);
    for (const inner of Object.values(value)) deepFreeze(inner);
  }
  return value;
}

/**
 * The page's sender with a clock in ms. Keeps every packet sent, each read back as the helper
 * would (it must read), and every result. With `auto`, every packet is answered at once, as a
 * helper that applied it all and holds what the packet holds.
 */
class Phone {
  constructor({ epoch = 1, w = 1920, h = 1080, auto = false } = {}) {
    this.state = SENDER_START;
    this.packets = [];
    this.results = [];
    this.at = 0;
    this.ans = 0;
    this.auto = auto;
    this.do({ type: 'control', epoch, w, h, at: 0 });
  }

  do(ev) {
    this.at = ev.at;
    const r = inpSender(deepFreeze(this.state), ev);
    this.state = r.state;
    this.results.push(r);
    for (const bytes of r.send) {
      const read = readInp(bytes, { epoch: this.state.epoch, w: this.state.w, h: this.state.h });
      assert.ok(read.reads, `a packet the helper reads, at ${ev.at}: ${JSON.stringify(read)}`);
      this.packets.push({ at: ev.at, ...read.reads });
    }
    if (this.auto && r.send.length > 0) this.answerLast(ev.at);
    return r;
  }

  input(at, ...items) {
    return this.do({ type: 'input', at, items });
  }

  tick(at, frame = false) {
    return this.do({ type: 'tick', at, frame });
  }

  answer(at, fields) {
    if (fields.ans === undefined) fields = { ...fields, ans: this.ans + 1 };
    this.ans = Math.max(this.ans, fields.ans);
    return this.do({ type: 'answer', at, bytes: answerBytes({ epoch: this.state.epoch, ...fields }) });
  }

  /** The newest packet answered: all of it handled, its held sets held. */
  answerLast(at, over = {}) {
    const last = this.packets.at(-1);
    return this.answer(at, { pkt: last.pkt, done: last.next - 1, buttons: last.buttons, keys: last.keys, ...over });
  }

  /** A tick every ms up to `to`; every `frame` ms it is a frame's. */
  run(to, frame = 0) {
    for (let at = Math.floor(this.at) + 1; at <= to; at += 1) this.tick(at, frame > 0 && at % frame === 0);
  }

  sentAt() {
    return this.packets.map((p) => p.at);
  }

  /** Each event once, by its number, with when it first went. */
  issued() {
    const byNumber = new Map();
    for (const p of this.packets) {
      p.events.forEach((event, i) => {
        const number = p.next - p.events.length + i;
        if (!byNumber.has(number)) byNumber.set(number, { number, at: p.at, event });
      });
    }
    return [...byNumber.values()].sort((a, b) => a.number - b.number);
  }

  refused() {
    return this.results.flatMap((r) => r.refused);
  }
}

const press = (x, y, button = 'left') => ({ type: 'button', button, down: true, x, y });
const lift = (x, y, button = 'left') => ({ type: 'button', button, down: false, x, y });
const place = (x, y) => ({ type: 'place', x, y });
const tapKey = (key, count = 1) => ({ type: 'key', key, action: 'tap', count });
const keyDown = (key) => ({ type: 'key', key, action: 'down' });
const keyUp = (key) => ({ type: 'key', key, action: 'up' });
const change = (back, text) => ({ type: 'text', back, text });
const scroll = (dx, dy, x = 10, y = 20) => ({ type: 'wheel', dx, dy, x, y });
const RELEASE = Object.freeze({ type: 'rel' });
const btnEvent = (button, action, x, y) => ({ kind: 'btn', button, action, x, y });
const keyEvent = (code, action, count = 1) => ({ kind: 'key', code, action, count });
const txtEvent = (text) => ({ kind: 'txt', text });
const whlEvent = (dx, dy, x = 10, y = 20) => ({ kind: 'whl', dx, dy, x, y });
const BACKSPACE = 0x0e;

test('the sender\'s numbers are the design\'s', () => {
  assert.deepEqual(
    { RESEND_MS, HEARTBEAT_MS, MOVE_GAP_MS, UNANSWERED_MS, UNANSWERED_EVERY_MS, WHEEL_EVERY_MS, ROOM_EVENTS, ROOM_BYTES },
    { RESEND_MS: 33, HEARTBEAT_MS: 100, MOVE_GAP_MS: 8, UNANSWERED_MS: 1000, UNANSWERED_EVERY_MS: 100, WHEEL_EVERY_MS: 10, ROOM_EVENTS: 48, ROOM_BYTES: 900 },
  );
  assert.deepEqual({ ...TEXT_PACE }, { EVERY_MS: 100, UNITS: 100 });
  assert.deepEqual({ ...BACK_PACE }, { EVERY_MS: 1000, TAPS: 40, IN_ONE: 32 });
  assert.ok(Object.isFrozen(SENDER_START));
  assert.equal(SENDER_START.epoch, 0);
});

test('a new event goes at once, and the events of one handler go in one packet, numbered from 1', () => {
  const p = new Phone();
  const r = p.input(0, press(960, 540), lift(960, 540));
  assert.equal(r.send.length, 1);
  assert.deepEqual(p.packets[0], {
    at: 0, epoch: 1, pkt: 1, next: 3, x: 960, y: 540, pos: true, buttons: 0, keys: [],
    events: [btnEvent(0, 1, 960, 540), btnEvent(0, 0, 960, 540)],
  });
});

test('an unconfirmed event goes again every 33 ms with a new packet number, until an answer confirms it', () => {
  const p = new Phone();
  p.input(0, press(960, 540), lift(960, 540));
  p.run(100);
  assert.deepEqual(p.sentAt(), [0, 33, 66, 99]);
  assert.deepEqual(p.packets.map((x) => x.pkt), [1, 2, 3, 4]);
  assert.ok(p.packets.every((x) => x.events.length === 2 && x.next === 3));
  p.answer(100, { pkt: 4, done: 2 });
  p.run(3000);
  assert.equal(p.packets.length, 4, 'nothing held, nothing unconfirmed: nothing more goes');
});

test('while anything is held a packet goes at least every 100 ms, with no events once all are confirmed', () => {
  const p = new Phone();
  p.input(0, press(10, 20));
  p.answer(5, { pkt: 1, done: 1, buttons: 1 });
  p.run(350);
  assert.deepEqual(p.sentAt(), [0, 100, 200, 300]);
  assert.ok(p.packets.slice(1).every((x) => x.events.length === 0 && x.buttons === 1 && x.next === 2));
});

test('a click and the wheel carry their own place; the packet carries the newest, in whole pixels kept on the picture', () => {
  const p = new Phone();
  p.input(0, press(100, 200), place(300.9, 400.2), scroll(0, 120, 300, 400));
  assert.deepEqual(p.packets[0].events, [btnEvent(0, 1, 100, 200), whlEvent(0, 120, 300, 400)]);
  assert.deepEqual([p.packets[0].x, p.packets[0].y], [300, 400]);
  p.input(5, lift(5000, -3));
  assert.deepEqual(p.packets.at(-1).events.at(-1), btnEvent(0, 0, 1919, 0));
});

test('new input stays within 48 events and 900 bytes unconfirmed; ups and a release all go past it', () => {
  const p = new Phone();
  p.input(0, press(1, 1), ...Array.from({ length: 47 }, () => tapKey('Escape')));
  assert.equal(p.state.unconfirmed.length, 48);
  const r = p.input(1, tapKey('Tab'), lift(1, 1), RELEASE);
  assert.deepEqual(r.refused, [{ item: tapKey('Tab'), why: 'room' }]);
  assert.equal(p.packets.at(-1).events.length, 50);
  assert.deepEqual(p.packets.at(-1).events.slice(-2), [btnEvent(0, 0, 1, 1), { kind: 'rel' }]);

  // 8 pieces of 40 three-byte characters: 7 fit in 900 bytes, the 8th stops the change.
  const q = new Phone();
  const text = '\u{753B}'.repeat(320);
  q.input(0, change(0, text));
  q.run(400);
  const pieces = q.issued().map((e) => e.event);
  assert.deepEqual(pieces, Array(7).fill(txtEvent('\u{753B}'.repeat(40))));
  assert.deepEqual(q.refused(), [{ item: change(0, text), why: 'room' }]);
  assert.equal(q.results.filter((r2) => r2.emptyTail).length, 1);
  assert.ok(q.packets.every((x) => x.events.reduce((sum, e) => sum + 2 + new TextEncoder().encode(e.text).length, 0) <= ROOM_BYTES));
});

test('Backspaces go at most 32 to an event and 40 in a second, and the text of their change waits for them', () => {
  const p = new Phone({ auto: true });
  p.input(0, change(100, 'abc'));
  p.run(2100);
  assert.deepEqual(p.issued().map(({ at, event }) => [at, event]), [
    [0, keyEvent(BACKSPACE, 2, 32)],
    [1000, keyEvent(BACKSPACE, 2, 32)],
    [2000, keyEvent(BACKSPACE, 2, 32)],
    [2000, keyEvent(BACKSPACE, 2, 4)],
    [2000, txtEvent('abc')],
  ]);
});

test('text goes 100 UTF-16 units in any 100 ms, in events of at most 120 bytes, cut only between whole characters', () => {
  const p = new Phone({ auto: true });
  p.input(0, change(0, 'a'.repeat(250)));
  p.run(300);
  assert.deepEqual(p.issued().map(({ at, event }) => [at, event.text.length]), [[0, 100], [100, 100], [200, 50]]);

  const smile = new Phone({ auto: true });
  smile.input(0, change(0, '\u{1F600}'.repeat(60)));
  smile.run(200);
  assert.deepEqual(smile.issued().map(({ at, event }) => [at, event.text]), [[0, '\u{1F600}'.repeat(30)], [100, '\u{1F600}'.repeat(30)]]);

  const coder = '\u{1F469}\u{200D}\u{1F4BB}';
  const joined = new Phone({ auto: true });
  joined.input(0, change(0, coder.repeat(12)));
  assert.deepEqual(joined.issued().map(({ event }) => event.text), [coder.repeat(10), coder.repeat(2)]);
});

test('Enter and Tab inside a text go as taps between its text events, a CR and LF as one Enter; characters the wire can\'t carry are left out', () => {
  const p = new Phone();
  p.input(0, change(0, 'hi\r\nyou\tme'), change(0, 'a\u0007b\uD800c\u0085'));
  assert.deepEqual(p.issued().map((e) => e.event), [
    txtEvent('hi'), keyEvent(0x1c, 2), txtEvent('you'), keyEvent(0x0f, 2), txtEvent('me'), txtEvent('abc'),
  ]);
});

test('a change that held characters the wire can\'t carry empties the tail, so a later Backspace can\'t count them', () => {
  const p = new Phone();
  const r = p.input(0, change(0, 'a\u000Bb\u0085c\uD800'));
  assert.equal(r.emptyTail, true);
  assert.deepEqual(p.issued().map((e) => e.event), [txtEvent('abc')]);
  assert.equal(p.input(5, change(0, 'd\te\n')).emptyTail, false, 'a Tab and an Enter go as keys: nothing is left out');
});

test('the event numbers keep the order input came in: nothing passes a change that waits for its pace', () => {
  const sent = (p) => p.issued().map(({ at, event }) => [at, event.kind === 'txt' ? event.text.length : event]);
  // A Compose line with its Enter, in one list: the text, then the Enter.
  const line = new Phone({ auto: true });
  line.input(0, change(0, 'line'), tapKey('Enter'));
  assert.deepEqual(sent(line), [[0, 4], [0, keyEvent(0x1c, 2)]]);
  // An Enter 20 ms after a long text waits for the end of the text.
  const long = new Phone({ auto: true });
  long.input(0, change(0, 'a'.repeat(150)));
  long.input(20, tapKey('Enter'));
  long.run(300);
  assert.deepEqual(sent(long), [[0, 100], [100, 50], [100, keyEvent(0x1c, 2)]]);
  // A click after a change with 60 Backspaces lands after all of them, not between.
  const click = new Phone({ auto: true });
  click.input(0, change(60, 'x'));
  click.input(10, press(5, 5), lift(5, 5));
  click.run(1200);
  assert.deepEqual(sent(click), [
    [0, keyEvent(BACKSPACE, 2, 32)], [1000, keyEvent(BACKSPACE, 2, 28)], [1000, 1],
    [1000, btnEvent(0, 1, 5, 5)], [1000, btnEvent(0, 0, 5, 5)],
  ]);
  // A key row key, a chord and the wheel during a paste wait too, each in its place.
  const paste = new Phone({ auto: true });
  paste.input(0, change(0, 'b'.repeat(250)));
  paste.input(50, tapKey('Escape'), keyDown('ControlLeft'), { type: 'chr', char: 'v' }, keyUp('ControlLeft'), scroll(0, 120));
  paste.run(400);
  assert.deepEqual(sent(paste), [
    [0, 100], [100, 100], [200, 50], [200, keyEvent(0x01, 2)], [200, keyEvent(0x1d, 1)], [200, { kind: 'chr', unit: 0x76 }],
    [200, keyEvent(0x1d, 0)], [200, whlEvent(0, 120)],
  ]);
});

test('while it waits behind a change, a button or a key is not held yet, and an up keeps it held until it goes', () => {
  const p = new Phone({ auto: true });
  p.input(0, change(0, 'a'.repeat(150)), press(5, 5));
  assert.equal(p.packets[0].buttons, 0, 'the down waits behind the text');
  p.run(100);
  assert.deepEqual([p.packets.at(-1).at, p.packets.at(-1).buttons], [100, 1]);
  p.input(120, change(0, 'c'.repeat(150)), lift(5, 5));
  p.run(299);
  assert.equal(p.packets.at(-1).buttons, 1, 'the up waits too: still held');
  p.run(300);
  assert.deepEqual([p.packets.at(-1).at, p.packets.at(-1).buttons], [300, 0]);
  assert.deepEqual(p.packets.at(-1).events.at(-1), btnEvent(0, 0, 5, 5));
});

test('the wheel goes at most every 10 ms, adds up the steps between, and keeps within 1,200 each way', () => {
  const p = new Phone({ auto: true });
  p.input(0, scroll(0, 120));
  p.input(3, scroll(0, 120));
  p.input(6, scroll(0, 120));
  p.run(19);
  p.input(20, scroll(-1000, 1000));
  p.input(22, scroll(-1000, 1000));
  p.input(24, scroll(-1000, 1000));
  p.run(60);
  // What is carried is one event's worth at most: more than that in 10 ms is past what the wire
  // carries, and is not kept to scroll on after the fingers stopped.
  assert.deepEqual(p.issued().map(({ at, event }) => [at, event.dx, event.dy]), [
    [0, 0, 120], [10, 0, 240], [20, -1000, 1000], [30, -1200, 1200],
  ]);
  // One item past an event's worth is not the page's own: refused.
  const r = p.input(70, scroll(0, 1201), scroll(-1201, 0));
  assert.deepEqual(r.refused.map((x) => x.why), ['bad', 'bad']);
  assert.equal(p.state.wheel, null);
});

test('144 frames a second of scroll never pass 100 wheel events in any second, and no step is lost', () => {
  const p = new Phone({ auto: true });
  let sum = 0;
  for (let i = 0; i < 432; i += 1) {
    const at = (i * 1000) / 144;
    p.input(at, scroll(0, -37));
    sum -= 37;
    p.tick(at, true);
    for (let ms = Math.floor(at) + 1; ms < ((i + 1) * 1000) / 144; ms += 1) p.tick(ms);
  }
  p.run(3500);
  const wheels = p.issued().filter((e) => e.event.kind === 'whl');
  assert.equal(wheels.reduce((total, e) => total + e.event.dy, 0), sum);
  for (const w of wheels) assert.ok(wheels.filter((o) => o.at >= w.at && o.at < w.at + 1000).length <= 100, `from ${w.at}`);
  assert.ok(wheels.length >= 290, `${wheels.length} events in 3 s`);
});

test('a chord goes in one packet: the modifier\'s down, the character key, then its up', () => {
  const p = new Phone();
  const r = p.input(0, keyDown('ControlLeft'), { type: 'chr', char: 'v' }, keyUp('ControlLeft'));
  assert.equal(r.send.length, 1);
  assert.deepEqual(p.packets[0].events, [keyEvent(0x1d, 1), { kind: 'chr', unit: 0x76 }, keyEvent(0x1d, 0)]);
  assert.deepEqual(p.packets[0].keys, []);
  p.input(5, keyDown('ShiftLeft'), keyDown('ControlLeft'));
  assert.deepEqual(p.packets.at(-1).keys, [0x1d, 0x2a], 'held keys lowest first');
});

test('a move alone goes on a drawn frame, one a frame at most, never within 8 ms of the last packet; the newest place wins', () => {
  const p = new Phone({ auto: true });
  assert.deepEqual(p.input(0, place(10, 10)).send, []);
  p.tick(1);
  assert.equal(p.packets.length, 0, 'not a frame');
  p.tick(2, true);
  assert.deepEqual(p.packets.map((x) => [x.at, x.x, x.events.length]), [[2, 10, 0]]);
  p.input(3, place(20, 20));
  p.input(4, place(30, 30));
  p.tick(5, true);
  assert.equal(p.packets.length, 1, 'within 8 ms of the last');
  p.tick(10, true);
  p.tick(11, true);
  assert.deepEqual(p.packets.map((x) => [x.at, x.x]), [[2, 10], [10, 30]]);
});

test('an answer: what it confirms is forgotten, held sets come from the newest only, t and proc the first time a packet number is seen', () => {
  const p = new Phone();
  p.input(0, press(5, 5), keyDown('ShiftLeft'));
  const first = p.answer(5, { ans: 2, pkt: 1, done: 2, t: 900, proc: 30, buttons: 1, keys: [0x2a] });
  assert.deepEqual(first.timing, { pkt: 1, t: 900, proc: 30 });
  assert.equal(first.answer.ans, 2);
  assert.deepEqual(p.state.unconfirmed, []);
  // An older answer, late: its held sets are not used, its packet number was seen.
  const late = p.answer(6, { ans: 1, pkt: 1, done: 1, t: 1, proc: 2 });
  assert.equal(late.timing, null);
  assert.equal(late.answer, null);
  assert.equal(late.letGo, false);
  assert.deepEqual([p.state.buttons, p.state.keys], [1, [0x2a]]);
  // Packet 3's answer before packet 2's: each is timed, once; packet 0 is never timed.
  assert.deepEqual(p.answer(7, { ans: 4, pkt: 3, done: 2, t: 30, proc: 3, buttons: 1, keys: [0x2a] }).timing, { pkt: 3, t: 30, proc: 3 });
  assert.deepEqual(p.answer(8, { ans: 3, pkt: 2, done: 2, t: 20, proc: 2 }).timing, { pkt: 2, t: 20, proc: 2 });
  assert.equal(p.answer(9, { ans: 5, pkt: 3, done: 2, t: 99, buttons: 1, keys: [0x2a] }).timing, null);
  const none = new Phone();
  assert.equal(none.answer(1, { pkt: 0, done: 0, t: 5 }).timing, null);
});

test('a refusal record repeated after its event was confirmed still names the event, and stops its change', () => {
  const p = new Phone();
  p.input(0, change(0, 'a'.repeat(150)));
  p.answer(5, { pkt: 1, done: 1 });
  const r = p.answer(6, { pkt: 1, done: 1, refusals: [{ event: 1, reason: 9 }] });
  assert.deepEqual(r.told, [{ number: 1, reason: 'mods', event: txtEvent('a'.repeat(100)) }]);
  assert.equal(r.emptyTail, true);
  p.run(300);
  assert.equal(p.issued().length, 1, 'the last 50 never went');
});

test('what the password box typed is on the wire as any text, and is forgotten once the PC has confirmed it', () => {
  // Full access, build step 3: the driver marks it `secret`.
  const hidden = (item) => ({ ...item, secret: true });
  const [p, plain] = [new Phone(), new Phone()];
  const items = [change(0, 'xyzzy'), { type: 'chr', char: 'k' }, tapKey('Enter')];
  const sent = p.input(0, ...items.map(hidden));
  // The packets are the same, byte for byte: no new wire message.
  assert.deepEqual(sent.send.map(toHex), plain.input(0, ...items).send.map(toHex));
  p.answer(5, { pkt: 1, done: 3 });
  plain.answer(5, { pkt: 1, done: 3 });
  const kept = JSON.stringify(p.state);
  assert.ok(JSON.stringify(plain.state).includes('xyzzy'), 'what is typed on the desktop is kept for its note');
  assert.equal(kept.includes('xyzzy'), false);
  assert.equal(kept.includes(String('k'.charCodeAt(0))), false);
  assert.deepEqual(p.state.recent.map((u) => u.event), [
    { kind: 'txt', secret: true }, { kind: 'chr', secret: true }, { kind: 'key', secret: true },
  ]);
  // A late refusal still stops the rest of its change, and can't say what it was.
  const late = p.answer(9, { pkt: 1, done: 3, refusals: [{ event: 2, reason: 7 }, { event: 1, reason: 9 }] });
  assert.deepEqual(late.told, [
    { number: 2, reason: 'nokey', event: { kind: 'chr', secret: true } }, { number: 1, reason: 'mods', event: { kind: 'txt', secret: true } },
  ]);
  assert.equal(late.emptyTail, true);
  // A long one, pasted: each piece is forgotten as it is confirmed, and the whole with the last.
  const q = new Phone({ auto: true });
  q.input(0, hidden(change(0, 'w'.repeat(250))));
  assert.ok(q.state.queue.length > 0, 'the rest waits for its pace');
  q.run(400);
  assert.equal(q.issued().length, 3);
  assert.equal(JSON.stringify(q.state).includes('w'.repeat(10)), false);
});

test('once all is confirmed, the phone lets go of what the newest answer lacks, with no up sent; not before', () => {
  const p = new Phone();
  p.input(0, press(5, 5));
  p.input(10, keyDown('ShiftLeft'));
  const early = p.answer(12, { pkt: 1, done: 1, buttons: 1 });
  assert.equal(early.letGo, false, 'the Shift down is not confirmed yet');
  assert.deepEqual(p.state.keys, [0x2a]);
  const refused = p.answer(15, { pkt: 2, done: 2, buttons: 1, refusals: [{ event: 2, reason: 4 }] });
  assert.equal(refused.letGo, true);
  assert.deepEqual(refused.told, [{ number: 2, reason: 'admin', event: keyEvent(0x2a, 1) }]);
  assert.deepEqual([p.state.buttons, p.state.keys], [1, []]);
  // The helper let go itself: an answer of its own with nothing held.
  const sent = p.packets.length;
  const silence = p.answer(600, { pkt: 2, done: 2 });
  assert.equal(silence.letGo, true);
  assert.deepEqual([p.state.buttons, p.state.keys], [0, []]);
  assert.equal(p.packets.length, sent, 'no up is sent for it');
  p.run(2000);
  assert.equal(p.packets.length, sent, 'and nothing held means no heartbeat');
});

test('one change, all or stop: a refusal of any of its events drops what is not issued yet and says to empty the tail, once', () => {
  const p = new Phone();
  p.input(0, change(0, 'a'.repeat(250)));
  const r = p.answer(10, { pkt: 1, done: 1, refusals: [{ event: 1, reason: 2 }] });
  assert.deepEqual(r.told, [{ number: 1, reason: 'cap', event: txtEvent('a'.repeat(100)) }]);
  assert.equal(r.emptyTail, true);
  p.run(400);
  assert.equal(p.issued().length, 1, 'the rest of the change never went');
  const again = p.answer(420, { pkt: 1, done: 1, refusals: [{ event: 1, reason: 2 }] });
  assert.deepEqual([again.told, again.emptyTail], [[], false], 'a repeated record is told once');
  const unknown = p.answer(430, { pkt: 1, done: 1, refusals: [{ event: 99, reason: 4 }] });
  assert.deepEqual(unknown.told, [], 'a record for an event this phone never issued');
  p.input(500, change(0, 'ok'));
  assert.deepEqual(p.issued().at(-1).event, txtEvent('ok'), 'the next change goes');
});

test('a character key refused, by the helper or by the phone, says to empty the tail: the box holds what the PC never typed', () => {
  const p = new Phone();
  const r = p.input(0, { type: 'chr', char: 'a' });
  assert.equal(r.emptyTail, false, 'sent: the tail stays');
  const told = p.answer(10, { pkt: 1, done: 1, refusals: [{ event: 1, reason: 7 }] });
  assert.deepEqual(told.told, [{ number: 1, reason: 'nokey', event: { kind: 'chr', unit: 0x61 } }]);
  assert.equal(told.emptyTail, true);
  // Refused on the phone: no answer for a second, so new input is refused there.
  const q = new Phone();
  q.input(0, tapKey('Escape'));
  q.run(1000);
  const refused = q.input(1001, { type: 'chr', char: 'b' });
  assert.deepEqual(refused.refused.map((x) => x.why), ['unanswered']);
  assert.equal(refused.emptyTail, true);
  // Any other refused input empties nothing.
  assert.equal(q.input(1002, tapKey('Escape')).emptyTail, false);
});

test('a new epoch starts clean: numbers from 1, nothing held, nothing unconfirmed, no place; an answer of another epoch changes nothing', () => {
  const p = new Phone();
  p.input(0, press(5, 5), keyDown('ShiftLeft'), tapKey('Escape'));
  p.do({ type: 'control', epoch: 2, w: 1280, h: 720, at: 10 });
  const s = p.state;
  assert.deepEqual([s.epoch, s.w, s.h, s.next, s.pkt, s.buttons, s.keys, s.unconfirmed, s.place], [2, 1280, 720, 1, 0, 0, [], [], null]);
  const old = inpSender(p.state, { type: 'answer', at: 11, bytes: answerBytes({ epoch: 1, ans: 9, pkt: 1, done: 3, buttons: 1 }) });
  assert.equal(old.state, p.state);
  assert.equal(old.answer, null);
  p.input(20, tapKey('Tab'));
  assert.deepEqual(p.packets.at(-1), {
    at: 20, epoch: 2, pkt: 1, next: 2, x: 0, y: 0, pos: false, buttons: 0, keys: [], events: [keyEvent(0x0f, 2)],
  });
  // The same epoch again changes nothing; a size alone keeps the numbers and the place within it.
  const same = inpSender(p.state, { type: 'control', epoch: 2, w: 1280, h: 720, at: 21 });
  assert.equal(same.state, p.state);
  p.input(22, place(1000, 700));
  p.do({ type: 'control', epoch: 2, w: 800, h: 600, at: 23 });
  assert.deepEqual([p.state.next, p.state.pkt, p.state.place], [2, 1, { x: 799, y: 599 }]);
});

// Full access, build step 1, the pane check's fault: the helper's quiet time after a return runs
// from the epoch's first good packet, so the page answers a new epoch at once with one packet that
// holds no event ("until the phone has answered the new epoch and one more second has passed").

test('control on in a new epoch: one packet with no event goes at once', () => {
  const p = new Phone();
  const r = p.do({ type: 'control', epoch: 2, w: 1280, h: 720, at: 10, empty: true });
  assert.equal(r.send.length, 1);
  assert.deepEqual(p.packets.at(-1), { at: 10, epoch: 2, pkt: 1, next: 1, x: 0, y: 0, pos: false, buttons: 0, keys: [], events: [] });
  // It waits for no answer: nothing goes again for it, and nothing is unanswered.
  assert.equal(r.due, null);
  assert.equal(p.state.waiting, null);
  p.run(2000);
  assert.deepEqual(p.sentAt(), [10]);
  assert.equal(p.state.unanswered, false);
  // The first input goes at once in the next packet, its events numbered from 1.
  p.input(2100, press(5, 5), lift(5, 5));
  assert.deepEqual([p.sentAt().at(-1), p.packets.at(-1).pkt, p.packets.at(-1).next], [2100, 2, 3]);
  // A sender that never had control answers its first epoch the same way.
  const first = inpSender(SENDER_START, { type: 'control', epoch: 1, w: 1920, h: 1080, at: 0, empty: true });
  assert.deepEqual(readInp(first.send[0], { epoch: 1, w: 1920, h: 1080 }).reads.events, []);
  // Without `empty`, as the fuzz and the replay drive it, a new epoch sends nothing, as before.
  assert.deepEqual(inpSender(SENDER_START, { type: 'control', epoch: 1, w: 1920, h: 1080, at: 0 }).send, []);
});

test('the same epoch again: nothing more goes', () => {
  const p = new Phone();
  p.do({ type: 'control', epoch: 2, w: 1280, h: 720, at: 10, empty: true });
  assert.deepEqual(p.do({ type: 'control', epoch: 2, w: 1280, h: 720, at: 20, empty: true }).send, []);
  // A new size alone keeps the epoch: nothing either.
  assert.deepEqual(p.do({ type: 'control', epoch: 2, w: 800, h: 600, at: 30, empty: true }).send, []);
  assert.deepEqual(p.sentAt(), [10]);
  // Epoch 0 sends nothing; the next new epoch is answered once.
  assert.deepEqual(p.do({ type: 'control', epoch: 0, w: 800, h: 600, at: 40, empty: true }).send, []);
  const back = p.do({ type: 'control', epoch: 3, w: 800, h: 600, at: 50, empty: true });
  assert.equal(back.send.length, 1);
  assert.deepEqual(p.packets.at(-1), { at: 50, epoch: 3, pkt: 1, next: 1, x: 0, y: 0, pos: false, buttons: 0, keys: [], events: [] });
});

test('at epoch 0 nothing is sent, not even a release all, and what was unconfirmed is thrown away', () => {
  const p = new Phone();
  p.input(0, press(5, 5));
  p.do({ type: 'control', epoch: 0, w: 1920, h: 1080, at: 10 });
  const r = p.input(20, RELEASE, tapKey('Enter'));
  assert.deepEqual(r.send, []);
  assert.deepEqual(r.refused.map((x) => x.why), ['off', 'off']);
  assert.equal(r.due, null);
  p.run(2000);
  assert.deepEqual(p.sentAt(), [0]);
  assert.deepEqual(p.state.unconfirmed, []);
  // A sender that never had control sends nothing either.
  const never = inpSender(SENDER_START, { type: 'input', at: 0, items: [tapKey('Enter')] });
  assert.deepEqual([never.send, never.refused.map((x) => x.why)], [[], ['off']]);
});

test('after a second with no answer: unanswered, one packet every 100 ms, new input refused; the first answer ends it', () => {
  const p = new Phone();
  p.input(0, press(5, 5));
  p.run(999);
  assert.equal(p.state.unanswered, false);
  assert.equal(p.sentAt().at(-1), 990, 'sent again every 33 ms');
  p.tick(1000);
  assert.equal(p.state.unanswered, true);
  p.run(1349);
  assert.deepEqual(p.sentAt().filter((at) => at > 990), [1090, 1190, 1290]);
  const r = p.input(1350, tapKey('Escape'), lift(5, 5));
  assert.deepEqual(r.refused, [{ item: tapKey('Escape'), why: 'unanswered' }]);
  assert.deepEqual(r.send, [], 'the up waits for the slow pace');
  p.run(1400);
  assert.deepEqual(p.packets.at(-1).at, 1390);
  assert.deepEqual(p.packets.at(-1).events, [btnEvent(0, 1, 5, 5), btnEvent(0, 0, 5, 5)]);
  const answered = p.answerLast(1410);
  assert.equal(answered.state.unanswered, false);
  assert.equal(answered.due, null, 'nothing held, nothing unconfirmed');
});

test('a last packet with nothing after it to send, whose answer is lost, makes nothing unanswered and sends nothing more', () => {
  // The end of a Pad stroke: a move alone, nothing held, nothing unconfirmed.
  const p = new Phone();
  p.input(0, place(10, 10));
  p.tick(16, true);
  assert.equal(p.packets.length, 1);
  p.run(3000, 16);
  assert.equal(p.packets.length, 1, 'no packet goes to ask');
  assert.equal(p.state.unanswered, false);
  // The next tap goes at once: it is not refused.
  const r = p.input(3000, press(5, 5), lift(5, 5));
  assert.deepEqual([r.refused, r.send.length], [[], 1]);
  // While something is unconfirmed or held, the second still counts from the first packet.
  p.run(3999);
  assert.equal(p.state.unanswered, false);
  p.tick(4000);
  assert.equal(p.state.unanswered, true);
});

test('the sender says when it next wants a tick', () => {
  const p = new Phone();
  assert.equal(p.input(0, press(5, 5)).due, 33, 'to send the down again');
  assert.equal(p.answer(5, { pkt: 1, done: 1, buttons: 1 }).due, 100, 'the heartbeat');
  assert.equal(p.input(10, change(80, '')).due, 43, 'to send the Backspaces again');
  const q = new Phone({ auto: true });
  q.input(0, change(80, ''));
  assert.equal(q.results.at(-1).due, 1000, 'answered: the next Backspaces wait for their second');
  assert.equal(q.input(1, scroll(0, 120)).due, 1000, 'and the wheel waits behind them');
  const w = new Phone({ auto: true });
  w.input(1, scroll(0, 120));
  assert.equal(w.input(2, scroll(0, 120)).due, 11, 'the wheel waits 10 ms');
  const r = new Phone();
  r.input(0, place(5, 5));
  assert.equal(r.results.at(-1).due, null, 'a move alone waits for a frame');
});

test('input the sender can\'t send is refused as bad, and nothing goes for it', () => {
  const p = new Phone();
  const bad = [
    { type: 'key', key: 'KeyA', action: 'tap', count: 1 }, keyDown('Enter'), keyUp('Backspace'), tapKey('Enter', 33), tapKey('Enter', 0),
    { type: 'key', key: 'Enter', action: 'hold' }, { type: 'chr', char: '\n' }, { type: 'chr', char: '\u{1F600}' },
    { type: 'chr', char: 'ab' }, change(201, 'x'), change(-1, 'x'), change(0, 5), place(NaN, 1), press(Infinity, 0),
    { type: 'button', button: 'fourth', down: true, x: 1, y: 1 }, scroll(0.5, 0), { type: 'zap' }, null,
  ];
  const r = p.input(0, ...bad);
  assert.deepEqual(r.refused.map((x) => x.why), bad.map(() => 'bad'));
  assert.deepEqual(r.send, []);
  assert.equal(p.state.bad, 0);
});

test('what typedStep gives goes into the sender as it is: its key taps and its changes', () => {
  const p = new Phone();
  const enter = typedStep(at(`${FILLER}ab`), down('Enter', 13));
  const back = typedStep(TYPED_START, down('Backspace', 8));
  const a = typedStep(TYPED_START, typed(`${FILLER}a`));
  for (const [ms, r] of [[0, enter], [100, back], [200, a]]) assert.deepEqual(p.input(ms, ...r.out).refused, []);
  assert.deepEqual(p.issued().map((e) => e.event), [keyEvent(0x1c, 2), keyEvent(BACKSPACE, 2), txtEvent('a')]);
});

test('a release all stops the sender\'s own backlog: no text, wheel step or press comes after it', () => {
  const p = new Phone();
  const r = p.input(0, change(0, 'a'.repeat(250)), press(5, 5), RELEASE);
  assert.equal(r.emptyTail, true, 'the change was cut short: the tail is emptied');
  p.run(500);
  assert.deepEqual(p.issued().map((e) => e.event), [{ kind: 'rel' }]);
  assert.equal(p.state.buttons, 0);
  // A wheel step still waiting for its 10 ms.
  const q = new Phone();
  q.input(0, scroll(0, 1200));
  q.input(5, scroll(0, 600));
  const after = q.input(6, RELEASE);
  assert.equal(after.emptyTail, false, 'no change was waiting');
  q.run(100);
  assert.deepEqual(q.issued().map((e) => e.event), [whlEvent(0, 1200), { kind: 'rel' }]);
});

test('a release all right after one that is not confirmed yet is not issued again, so packets keep within their limits', () => {
  const p = new Phone();
  p.input(0, press(5, 5));
  for (let i = 1; i <= 70; i += 1) p.input(i * 10, RELEASE);
  p.run(1500);
  assert.equal(p.state.bad, 0, 'buildInp never refused a packet');
  assert.deepEqual(p.issued().map((e) => e.event), [btnEvent(0, 1, 5, 5), { kind: 'rel' }]);
  assert.ok(p.packets.every((x) => x.events.length <= 64));
  // Once something new was issued, or the release was confirmed, the next one goes.
  p.answerLast(1500);
  p.input(1510, RELEASE);
  p.input(1520, press(6, 6), RELEASE);
  assert.deepEqual(p.issued().slice(2).map((e) => e.event), [{ kind: 'rel' }, btnEvent(0, 1, 6, 6), { kind: 'rel' }]);
});

test('a release all empties the phone\'s held sets, and an up of what isn\'t held sends nothing', () => {
  const p = new Phone();
  p.input(0, press(5, 5, 'right'), keyDown('AltLeft'));
  p.input(1, RELEASE);
  assert.deepEqual([p.state.buttons, p.state.keys], [0, []]);
  assert.deepEqual(p.packets.at(-1).events.at(-1), { kind: 'rel' });
  const r = p.input(2, lift(5, 5, 'middle'), keyUp('ShiftLeft'));
  assert.deepEqual([r.send, r.refused], [[], []]);
});

// ---- inp: the shared runs ----------------------------------------------------

test('the shared runs: each packet reads as the gate takes it and builds back byte for byte, and each answer reads', () => {
  const runs = VECTORS.inp.runs;
  assert.ok(Array.isArray(runs) && runs.length >= 16, 'inp.runs holds the runs');
  let packets = 0;
  for (const run of runs) {
    let picture = { epoch: 0, w: 0, h: 0 };
    assert.ok(run.steps[0].begin, `${run.why}: it starts with a grant`);
    for (const [i, step] of run.steps.entries()) {
      const where = `${run.why}: step ${i}`;
      if (step.begin) picture = { epoch: step.begin.epoch, w: step.begin.w, h: step.begin.h };
      if (step.packet !== undefined) {
        packets += 1;
        const read = readInp(fromHex(step.packet), picture);
        if (step.gives === 'stale') {
          assert.deepEqual(read, { stale: true }, where);
        } else if (step.gives === 'bad' || step.gives === 'protocol') {
          assert.ok(read.fault, where);
        } else {
          assert.ok(read.reads, where);
          assert.equal(toHex(buildInp(read.reads, picture)), step.packet, where);
        }
      }
      if (step.answer !== null) {
        const answer = readInpAnswer(fromHex(step.answer));
        assert.ok(answer, where);
        assert.deepEqual([answer.epoch, answer.t, answer.proc], [picture.epoch, step.at * 90, 0], where);
      }
    }
  }
  assert.ok(packets >= 60, `${packets} packets`);
});

// ---- Typing: the key row's modifiers and their chords ---------------------------
// "The key row" and "What goes as text and what as keys" in the stage 2 design. `mods` is Ctrl,
// Alt, Shift, Win, one character each: '-' off, 'a' armed, 'l' locked.

const CTRL = 'ControlLeft';
const ALT = 'AltLeft';
const SHIFT = 'ShiftLeft';
const WIN = 'MetaLeft';
const modTap = (m, at) => ({ type: 'tap', m, at });
const chr = (char) => ({ type: 'chr', char });
/** The modifiers after a run of events, from all off. */
const modsRun = (...events) => events.reduce((s, ev) => modsAfter(deepFreeze(s), ev), { mods: MODS_OFF, modAt: 0 });

test('the keyboard\'s numbers and the modifiers\' order are the design\'s', () => {
  assert.deepEqual(
    { LOCK_MS, KEY_REPEAT_AFTER_MS, KEY_REPEAT_EVERY_MS, KEYBOARD_LEAST, KEYBOARD_GONE_MS },
    { LOCK_MS: 300, KEY_REPEAT_AFTER_MS: 400, KEY_REPEAT_EVERY_MS: 50, KEYBOARD_LEAST: 120, KEYBOARD_GONE_MS: 400 },
  );
  assert.deepEqual([...MOD_KEYS], [CTRL, ALT, SHIFT, WIN], 'down in the order Ctrl, Alt, Shift, Win');
  assert.ok(MOD_KEYS.every((name) => HELD_KEYS.includes(name)));
  assert.equal(MODS_OFF, '----');
});

test('the keyboard has 1 s to come up after a tap on ⌨', () => {
  assert.equal(input.KEYBOARD_COMES_MS, 1000);
});

test('modsAfter: a tap arms, a second within 300 ms locks, a later tap or a tap on a locked one turns it off', () => {
  const t = 10_000;
  assert.deepEqual(modsRun(modTap(CTRL, t)), { mods: 'a---', modAt: t });
  assert.deepEqual(modsRun(modTap(CTRL, 100)), { mods: 'a---', modAt: 100 }, 'a first tap arms, however soon');
  // The second tap within 300 ms locks: at 300 ms still, at 301 ms it turns it off.
  assert.deepEqual(modsRun(modTap(CTRL, t), modTap(CTRL, t + 300)), { mods: 'l---', modAt: t + 300 });
  assert.deepEqual(modsRun(modTap(CTRL, t), modTap(CTRL, t + 301)), { mods: '----', modAt: t + 301 });
  // A tap on a locked one turns it off, however soon.
  assert.deepEqual(modsRun(modTap(SHIFT, t), modTap(SHIFT, t + 100), modTap(SHIFT, t + 150)), { mods: '----', modAt: t + 150 });
  // Each has its own place: Ctrl, Alt, Shift, Win.
  assert.equal(modsRun(modTap(ALT, t)).mods, '-a--');
  assert.equal(modsRun(modTap(SHIFT, t)).mods, '--a-');
  assert.equal(modsRun(modTap(WIN, t)).mods, '---a');
  assert.equal(modsRun(modTap(CTRL, t), modTap(SHIFT, t + 400), modTap(SHIFT, t + 500)).mods, 'a-l-');
  // A tap it can't read changes nothing.
  const s = deepFreeze({ mods: 'a---', modAt: t });
  for (const bad of [modTap('KeyA', t + 10), modTap('Escape', t + 10), modTap(CTRL, Number.NaN), { type: 'press', m: CTRL, at: t }, null]) {
    assert.deepEqual(modsAfter(s, bad), s, JSON.stringify(bad));
  }
});

test('modsAfter: a use turns the armed ones off, the PC letting go turns those locked off, and off turns all off', () => {
  const s = deepFreeze({ mods: 'a-la', modAt: 5 });
  assert.deepEqual(modsAfter(s, { type: 'used' }), { mods: '--l-', modAt: 5 });
  // An armed one is not down at the PC, so the PC can't let go of it: it stays.
  assert.deepEqual(modsAfter(s, { type: 'let_go', keys: [SHIFT, CTRL] }), { mods: 'a--a', modAt: 5 });
  assert.deepEqual(modsAfter(s, { type: 'let_go', keys: [WIN] }), { mods: 'a-la', modAt: 5 });
  assert.deepEqual(modsAfter(s, { type: 'off' }), { mods: '----', modAt: 5 });
  // From a model: only its modifiers are read.
  assert.deepEqual(modsAfter(deepFreeze({ control: 'on', mods: 'l---', modAt: 9 }), { type: 'off' }), { mods: '----', modAt: 9 });
});

test('chordOf: downs in the order Ctrl, Alt, Shift, Win and ups in reverse, letters lower-cased, locked modifiers left out', () => {
  assert.deepEqual(chordOf('a---', chr('z')), [keyDown(CTRL), chr('z'), keyUp(CTRL)]);
  assert.deepEqual(chordOf('aaaa', tapKey('Escape')), [
    keyDown(CTRL), keyDown(ALT), keyDown(SHIFT), keyDown(WIN), tapKey('Escape'), keyUp(WIN), keyUp(SHIFT), keyUp(ALT), keyUp(CTRL),
  ]);
  assert.deepEqual(chordOf('-a-a', chr('d')), [keyDown(ALT), keyDown(WIN), chr('d'), keyUp(WIN), keyUp(ALT)]);
  // The phone keyboard's own capitals never add a Shift: Ctrl and "Z" is undo, not redo.
  assert.deepEqual(chordOf('a---', chr('Z')), [keyDown(CTRL), chr('z'), keyUp(CTRL)]);
  assert.deepEqual(chordOf('a---', chr('\xC9')), [keyDown(CTRL), chr('\xE9'), keyUp(CTRL)]);
  assert.deepEqual(chordOf('a---', chr('7')), [keyDown(CTRL), chr('7'), keyUp(CTRL)]);
  // A capital whose small letter is more than one unit stays as it is.
  assert.deepEqual(chordOf('a---', chr('İ')), [keyDown(CTRL), chr('İ'), keyUp(CTRL)]);
  // A locked one is down already and stays down: Task Manager's chord with Shift locked.
  assert.deepEqual(chordOf('a-l-', tapKey('Escape')), [keyDown(CTRL), tapKey('Escape'), keyUp(CTRL)]);
  assert.deepEqual(chordOf('--l-', chr('A')), [chr('a')]);
  assert.deepEqual(chordOf(MODS_OFF, tapKey('Tab', 3)), [tapKey('Tab', 3)]);
});

test('lockMoves: a modifier locked goes down at once, and up when it is unlocked; an armed one is not down', () => {
  assert.deepEqual(lockMoves('----', 'a---'), []);
  assert.deepEqual(lockMoves('a---', 'l---'), [keyDown(CTRL)]);
  assert.deepEqual(lockMoves('l---', '----'), [keyUp(CTRL)]);
  assert.deepEqual(lockMoves('--l-', 'l-l-'), [keyDown(CTRL)]);
  assert.deepEqual(lockMoves('a---', '----'), []);
  assert.deepEqual(lockMoves('----', 'llll'), [keyDown(CTRL), keyDown(ALT), keyDown(SHIFT), keyDown(WIN)]);
  assert.deepEqual(lockMoves('llll', '----'), [keyUp(WIN), keyUp(SHIFT), keyUp(ALT), keyUp(CTRL)]);
});

test('a chord goes in one packet, and a locked modifier is held from its lock to its unlock', () => {
  const p = new Phone({ auto: true });
  p.input(0, ...lockMoves('----', '--l-'));
  p.input(50, ...chordOf('a-l-', chr('Z')));
  p.input(100, ...lockMoves('--l-', '----'));
  const [lock, chord, unlock] = p.packets;
  assert.deepEqual([lock.events, lock.keys], [[keyEvent(0x2a, 1)], [0x2a]]);
  assert.deepEqual([chord.events, chord.keys], [[keyEvent(0x1d, 1), { kind: 'chr', unit: 0x7a }, keyEvent(0x1d, 0)], [0x2a]]);
  assert.deepEqual([unlock.events, unlock.keys], [[keyEvent(0x2a, 0)], []]);
  assert.deepEqual(p.refused(), []);
});

// ---- Typing: the paste check ---------------------------------------------------
// "The ⋯ panel": Paste from phone, and a paste into the box, go through the same check.

test('pasteCheck: send up to 200 with no line break, ask past that or with any, too_long past 10,000', () => {
  assert.deepEqual({ PASTE_AT_ONCE, PASTE_MOST }, { PASTE_AT_ONCE: 200, PASTE_MOST: 10_000 });
  assert.deepEqual(pasteCheck('a'.repeat(200)), { verdict: 'send', chars: 200, breaks: 0 });
  assert.deepEqual(pasteCheck('a'.repeat(201)), { verdict: 'ask', chars: 201, breaks: 0 });
  // Any line break asks, since each is sent as Enter.
  assert.deepEqual(pasteCheck('one\ntwo'), { verdict: 'ask', chars: 7, breaks: 1 });
  // A CR and LF together are one line break, as typedParts sends them; a tab is none.
  assert.deepEqual(pasteCheck('one\r\ntwo\rthree\n'), { verdict: 'ask', chars: 15, breaks: 3 });
  assert.deepEqual(pasteCheck('a\tb'), { verdict: 'send', chars: 3, breaks: 0 });
  // Characters are counted as code points: an emoji is one.
  assert.deepEqual(pasteCheck('\u{1F600}'.repeat(200)), { verdict: 'send', chars: 200, breaks: 0 });
  assert.deepEqual(pasteCheck('a'.repeat(10_000)), { verdict: 'ask', chars: 10_000, breaks: 0 });
  assert.deepEqual(pasteCheck('a'.repeat(10_001)), { verdict: 'too_long', chars: 10_001, breaks: 0 });
  assert.deepEqual(pasteCheck('a\n'.repeat(6000)), { verdict: 'too_long', chars: 12_000, breaks: 6000 });
  for (const none of ['', undefined, null, 5]) assert.deepEqual(pasteCheck(none), { verdict: 'send', chars: 0, breaks: 0 });
});

// ---- Typing: what goes as text and what as keys ----------------------------------
// typedStep's items and the modifiers, to the sender's items. `used`: armed modifiers were used,
// so they turn off. `empty`: the tail is emptied, since the PC may have done other than type it.

test('with no modifier, what the box gives goes as it is, and a paste is handed on', () => {
  const out = [change(2, 'he '), tapKey('Enter'), { type: 'paste', text: 'one\ntwo' }];
  assert.deepEqual(typedItems(out, MODS_OFF), { items: out, used: false, empty: false });
  assert.deepEqual(typedItems([], 'a---'), { items: [], used: false, empty: false });
  assert.deepEqual(typedItems([{ type: 'paste', text: 'x' }], 'l---'), { items: [{ type: 'paste', text: 'x' }], used: false, empty: false });
});

test('a change with a modifier armed: the first character makes the chord, the rest goes as text', () => {
  // Ctrl armed, then z: Ctrl+Z, and Ctrl is used. The box holds a z the PC never typed.
  assert.deepEqual(typedItems([change(0, 'z')], 'a---'), { items: [keyDown(CTRL), chr('z'), keyUp(CTRL)], used: true, empty: true });
  assert.deepEqual(typedItems([change(0, 'Z')], 'a---').items, [keyDown(CTRL), chr('z'), keyUp(CTRL)], 'lower-cased');
  // A swiped word: its first letter makes the chord, the rest goes after it as text.
  assert.deepEqual(typedItems([change(0, 'hello ')], 'a---'), {
    items: [keyDown(CTRL), chr('h'), keyUp(CTRL), change(0, 'ello ')], used: true, empty: true,
  });
  // A Backspace first, or an Enter or a Tab, goes as that key inside the chord.
  assert.deepEqual(typedItems([change(1, '')], 'a---').items, [keyDown(CTRL), tapKey('Backspace'), keyUp(CTRL)]);
  assert.deepEqual(typedItems([change(3, 'ab')], 'a---').items, [keyDown(CTRL), tapKey('Backspace'), keyUp(CTRL), change(2, 'ab')]);
  assert.deepEqual(typedItems([change(0, '\nok')], '-a--').items, [keyDown(ALT), tapKey('Enter'), keyUp(ALT), change(0, 'ok')]);
  assert.deepEqual(typedItems([change(0, '\r\nok')], '-a--').items, [keyDown(ALT), tapKey('Enter'), keyUp(ALT), change(0, 'ok')]);
  assert.deepEqual(typedItems([change(0, '\t')], '---a').items, [keyDown(WIN), tapKey('Tab'), keyUp(WIN)]);
  // A real key from the box (an Enter, a Backspace on an empty tail, an arrow) is a use too.
  assert.deepEqual(typedItems([tapKey('ArrowLeft')], 'a-a-'), {
    items: [keyDown(CTRL), keyDown(SHIFT), tapKey('ArrowLeft'), keyUp(SHIFT), keyUp(CTRL)], used: true, empty: true,
  });
  // Only the first is the use: what comes after it in the same step goes as it would without.
  assert.deepEqual(typedItems([tapKey('Enter'), change(0, 'a')], 'a---').items, [keyDown(CTRL), tapKey('Enter'), keyUp(CTRL), change(0, 'a')]);
  // ⇧ alone armed: the PC types one character for the one in the box, so the tail stays.
  assert.deepEqual(typedItems([change(0, 'z')], '--a-'), { items: [keyDown(SHIFT), chr('z'), keyUp(SHIFT)], used: true, empty: false });
  assert.deepEqual(typedItems([change(1, '')], '--a-'), { items: [keyDown(SHIFT), tapKey('Backspace'), keyUp(SHIFT)], used: true, empty: false });
});

test('with a modifier locked every character goes as a character key, and Backspace, Enter and Tab as keys', () => {
  // Shift locked: the phone's capitals and small letters alike, as the PC's Shift makes them. The
  // PC types one character for each in the box, so the tail stays.
  assert.deepEqual(typedItems([change(0, 'Ab1!')], '--l-'), { items: [chr('a'), chr('b'), chr('1'), chr('!')], used: false, empty: false });
  assert.deepEqual(typedItems([change(1, '')], '--l-'), { items: [change(1, '')], used: false, empty: false });
  // Ctrl, Alt or Win locked: shortcuts, not text, so the tail is emptied.
  for (const mods of ['l---', '-l--', '---l', '--ll']) {
    assert.deepEqual(typedItems([change(0, 'ab')], mods), { items: [chr('a'), chr('b')], used: false, empty: true }, mods);
  }
  // Its Backspaces first, then its characters, with Enter and Tab as keys between, in order.
  assert.deepEqual(typedItems([change(2, 'x\ny\tz')], 'l---').items, [change(2, ''), chr('x'), tapKey('Enter'), chr('y'), tapKey('Tab'), chr('z')]);
  // Armed and locked: the first makes the chord with the armed one, the rest go as character keys.
  assert.deepEqual(typedItems([change(0, 'st')], 'a-l-'), { items: [keyDown(CTRL), chr('s'), keyUp(CTRL), chr('t')], used: true, empty: true });
  assert.deepEqual(typedItems([change(0, 'st')], 'l-a-'), { items: [keyDown(SHIFT), chr('s'), keyUp(SHIFT), chr('t')], used: true, empty: true });
  // A key from the box under a locked one: it is down already, so the key alone. A key other than
  // Backspace with Shift (a selection, a Shift+Enter) may do other than the box did: emptied.
  assert.deepEqual(typedItems([tapKey('ArrowRight')], '--l-'), { items: [tapKey('ArrowRight')], used: false, empty: true });
  assert.deepEqual(typedItems([tapKey('ArrowRight')], '-l--'), { items: [tapKey('ArrowRight')], used: false, empty: true });
  assert.deepEqual(typedItems([change(0, 'a\tb')], '--l-').empty, true);
  assert.deepEqual(typedItems([change(0, '\tb')], '--a-'), { items: [keyDown(SHIFT), tapKey('Tab'), keyUp(SHIFT), change(0, 'b')], used: true, empty: true });
});

test('a character that can\'t be a character key goes as text and uses nothing', () => {
  // Outside the basic plane, as the first of a change with Ctrl armed: all of it as text, and
  // Ctrl stays armed for the next. The PC typed just what the box holds, so the tail stays.
  assert.deepEqual(typedItems([change(0, '\u{1F600}')], 'a---'), { items: [change(0, '\u{1F600}')], used: false, empty: false });
  assert.deepEqual(typedItems([change(0, '\u{1F600}a')], 'a---'), { items: [change(0, '\u{1F600}a')], used: false, empty: false });
  // With one locked it goes as text between the character keys. (With Ctrl, Alt or Win held the
  // helper refuses it: mods.)
  assert.deepEqual(typedItems([change(0, 'a\u{1F600}\u{1F600}b')], 'l---').items, [chr('a'), change(0, '\u{1F600}\u{1F600}'), chr('b')]);
  assert.deepEqual(typedItems([change(0, 'a\u0085b')], '--l-').items, [chr('a'), change(0, '\u0085'), chr('b')]);
});

test('a joined mark, an emoji joined with U+200D and a keycap are never split: each goes whole as text and uses nothing', () => {
  const marked = 'é';
  const family = '\u{1F468}‍\u{1F469}‍\u{1F467}';
  const keycap = '1️⃣';
  for (const whole of [marked, family, keycap]) {
    // Armed: as the first of a change it can't be a character key, so all of it goes as text, and
    // the modifier stays armed for the next.
    assert.deepEqual(typedItems([change(0, whole)], 'a---'), { items: [change(0, whole)], used: false, empty: false });
    assert.deepEqual(typedItems([change(0, `${whole}a`)], '-a--').items, [change(0, `${whole}a`)]);
    // Locked: whole, as text, between the character keys.
    for (const mods of ['l---', '--l-']) {
      assert.deepEqual(typedItems([change(0, `a${whole}b`)], mods).items, [chr('a'), change(0, whole), chr('b')]);
    }
  }
  // Armed, with a whole character after the first: the first makes the chord, the rest goes as text.
  assert.deepEqual(typedItems([change(0, `z${keycap}`)], 'a---').items, [keyDown(CTRL), chr('z'), keyUp(CTRL), change(0, keycap)]);
  // Two in a row, locked, go as one text.
  assert.deepEqual(typedItems([change(0, `${marked}${keycap}x`)], '--l-').items, [change(0, `${marked}${keycap}`), chr('x')]);
});

test('what the box gives, with the modifiers, reaches the stand-in helper as the PC would take it', () => {
  // Through the sender and the stand-in helper: Ctrl armed and a swiped word, then Shift locked
  // and two letters.
  const p = new Phone({ auto: true });
  const helper = standInHelper();
  helper.begin({ grant: 1, epoch: 1, w: 1920, h: 1080, can: { ptr: true, key: true, txt: true } }, 0);
  const sent = (at, items) => {
    for (const bytes of p.input(at, ...items).send) helper.handle(bytes, at);
  };
  sent(0, typedItems([change(0, 'Zebra')], 'a---').items);
  sent(100, lockMoves('----', '--l-'));
  sent(200, typedItems([change(0, 'Hi')], '--l-').items);
  assert.deepEqual(helper.calls, [
    { call: 'key', code: 0x1d, down: true }, { call: 'char', unit: 0x7a, shift: false }, { call: 'key', code: 0x1d, down: false },
    { call: 'text', text: 'ebra' },
    { call: 'key', code: 0x2a, down: true }, { call: 'char', unit: 0x68, shift: true }, { call: 'char', unit: 0x69, shift: true },
  ]);
});

// ---- The gesture sorter ------------------------------------------------------

const PAD = Object.freeze({ mode: 'pad', accepts: true });
const TOUCH = Object.freeze({ mode: 'touch', accepts: true });
const HELD_PAD = Object.freeze({ mode: 'pad', accepts: false });
const HELD_TOUCH = Object.freeze({ mode: 'touch', accepts: false });

const fDown = (id, x, y, at, near = true) => ({ type: 'down', id, x, y, at, near });
const fMove = (id, x, y, at) => ({ type: 'move', id, x, y, at });
const fUp = (id, x, y, at) => ({ type: 'up', id, x, y, at });
const fCancel = (id, x, y, at) => ({ type: 'cancel', id, x, y, at });
const fTick = (at) => ({ type: 'tick', at });
const RESET = Object.freeze({ type: 'reset' });

const UNRING = Object.freeze({ a: 'unring' });
const REFUSED = Object.freeze({ a: 'refused' });
const bDown = (b) => ({ a: 'down', b });
const bUp = (b) => ({ a: 'up', b });
const goTo = (x, y) => ({ a: 'place', x, y });
const armed = (what) => ({ a: 'armed', what });
const ring = (x, y, from, to) => ({ a: 'ring', x, y, from, to });
const padMove = (dx, dy, at) => ({ a: 'move', dx, dy, at });
const CLICK = [bDown('left'), bUp('left')];
const RIGHT = [bDown('right'), bUp('right')];

/**
 * Finger events through the sorter one at a time, each state frozen first, so a sorter that
 * writes to what it was given throws. An event given as [event, cfg] runs with that cfg. Gives
 * each event's actions, the last state and the last due.
 */
function sortAll(events, cfg = PAD, from = SORT_START) {
  let state = from;
  let due = null;
  const outs = [];
  for (const item of events) {
    const [ev, own] = Array.isArray(item) ? item : [item, cfg];
    const r = sortTouch(deepFreeze(state), ev, own);
    assert.ok(Array.isArray(r.out), JSON.stringify(ev));
    outs.push(r.out);
    state = r.state;
    due = r.due;
  }
  return { outs, out: outs.flat(), state, due, st: state.st };
}

test('the sorter\'s thresholds are the design\'s starting values', () => {
  assert.deepEqual(
    { HOLD_MS, CTL_SLOP, SNAP_MS, SNAP_SLOP, TWO_TAP_MS, ZOOM_RATIO, ZOOM_LEAST, SCROLL_START, RING_FROM_MS, BAR_REACH },
    { HOLD_MS: 450, CTL_SLOP: 8, SNAP_MS: 500, SNAP_SLOP: 40, TWO_TAP_MS: 450, ZOOM_RATIO: 0.12, ZOOM_LEAST: 12, SCROLL_START: 16, RING_FROM_MS: 300, BAR_REACH: 24 },
  );
  assert.deepEqual(
    { FLING_MIN, FLING_MOST, FLING_WINDOW_MS, FLING_TAU_MS, FLING_STOP },
    { FLING_MIN: 300, FLING_MOST: 4000, FLING_WINDOW_MS: 100, FLING_TAU_MS: 325, FLING_STOP: 30 },
  );
  assert.ok(Object.isFrozen(SORT_START));
  assert.equal(SORT_START.st, 'none');
  const r = sortTouch(SORT_START, fTick(1000), PAD);
  assert.deepEqual([r.out, r.due, r.state.st], [[], null, 'none']);
});

test('Pad: one finger moves the pointer after 8 px, with no button, and the first 8 px are not caught up', () => {
  const landed = sortAll([fDown(1, 100, 100, 0)]);
  assert.deepEqual([landed.out, landed.st, landed.due], [[ring(null, null, RING_FROM_MS, HOLD_MS)], 'one', HOLD_MS]);
  const r = sortAll([fDown(1, 100, 100, 0), fMove(1, 105, 100, 10), fMove(1, 108, 100, 20), fMove(1, 109, 100, 30),
    fMove(1, 120, 105, 40), fMove(1, 125, 101, 50), fUp(1, 125, 101, 60)]);
  assert.deepEqual(r.outs, [
    [ring(null, null, 300, 450)], [], [], [UNRING], [padMove(11, 5, 40)], [padMove(5, -4, 50)], [],
  ]);
  assert.deepEqual([r.st, r.due], ['none', null]);
  // 8 px of travel is still a tap.
  const tap = sortAll([fDown(1, 100, 100, 0), fMove(1, 100, 108, 50), fUp(1, 100, 108, 100)]);
  assert.deepEqual(tap.outs.at(-1), [...CLICK, UNRING]);
});

test('Pad: a lift at 449 ms is a tap, at 450 ms a long press: a click, or a press and a drop', () => {
  const tap = sortAll([fDown(1, 50, 50, 1000), fUp(1, 50, 50, 1449)]);
  assert.deepEqual(tap.outs[1], [...CLICK, UNRING]);
  assert.deepEqual([tap.st, tap.due], ['none', null]);
  const long = sortAll([fDown(1, 50, 50, 1000), fUp(1, 50, 50, 1450)]);
  assert.deepEqual(long.outs[1], [armed('drag'), bDown('left'), bUp('left'), UNRING]);
  assert.equal(long.st, 'none');
});

test('Pad: a long press holds the left button at the tick, moving drags, lifting drops', () => {
  const early = sortAll([fDown(1, 50, 50, 0), fTick(449)]);
  assert.deepEqual([early.outs[1], early.st, early.due], [[], 'one', 450]);
  const r = sortAll([fDown(1, 50, 50, 0), fTick(449), fTick(450), fMove(1, 52, 50, 500), fMove(1, 70, 60, 520), fUp(1, 70, 60, 600)]);
  assert.deepEqual(r.outs, [
    [ring(null, null, 300, 450)], [], [armed('drag'), bDown('left')], [padMove(2, 0, 500)], [padMove(18, 10, 520)],
    [bUp('left'), UNRING],
  ]);
  assert.deepEqual([r.st, r.due], ['none', null]);
});

test('rule 0: a late timer can\'t turn a long press into a tap', () => {
  // No tick came: the lift at 700 ms runs the 450 ms tick first.
  assert.deepEqual(sortAll([fDown(1, 50, 50, 0), fUp(1, 50, 50, 700)]).outs[1], [armed('drag'), bDown('left'), bUp('left'), UNRING]);
  assert.deepEqual(sortAll([fDown(1, 50, 50, 0), fUp(1, 50, 50, 700)], TOUCH).outs[1], [armed('right'), goTo(50, 50), ...RIGHT, UNRING]);
  // A move past the slop after the due time: the press took first, so it drags.
  const late = sortAll([fDown(1, 50, 50, 0), fMove(1, 80, 50, 460)]);
  assert.deepEqual(late.outs[1], [armed('drag'), bDown('left'), padMove(30, 0, 460)]);
  // A second finger after the due time: the press took, and the finger is only counted.
  const second = sortAll([fDown(1, 50, 50, 0), fDown(2, 150, 50, 500)]);
  assert.deepEqual([second.outs[1], second.st], [[armed('drag'), bDown('left')], 'dragging']);
});

test('Touch: a tap jumps to where the finger landed and clicks; a second and a third tap snap to the first', () => {
  const r = sortAll([
    fDown(1, 100, 200, 0), fUp(1, 101, 202, 80),
    fDown(2, 120, 230, 300), fUp(2, 120, 230, 380),
    fDown(3, 90, 180, 700), fUp(3, 90, 180, 780),
  ], TOUCH);
  assert.deepEqual(r.outs[0], [ring(100, 200, 300, 450)]);
  for (const i of [1, 3, 5]) assert.deepEqual(r.outs[i], [goTo(100, 200), ...CLICK, UNRING], `tap ${i}`);
  assert.equal(r.st, 'none');
});

test('Touch: the snap holds within 500 ms and 40 px of the last tap, and not past either', () => {
  const second = (upAt, x) => sortAll([fDown(1, 100, 100, 0), fUp(1, 100, 100, 50), fDown(2, x, 100, 400), fUp(2, x, 100, upAt)], TOUCH).outs[3][0];
  assert.deepEqual(second(550, 140), goTo(100, 100));
  assert.deepEqual(second(551, 110), goTo(110, 100));
  assert.deepEqual(second(550, 141), goTo(141, 100));
});

test('Touch: the PC\'s own double-click time, from the grant, replaces the 500 ms of the snap', () => {
  const second = (upAt, cfg) => sortAll([fDown(1, 100, 100, 0), fUp(1, 100, 100, 50), fDown(2, 110, 100, 300), fUp(2, 110, 100, upAt)], cfg).outs[3][0];
  const quick = { ...TOUCH, snapMs: 300 };
  assert.deepEqual(second(350, quick), goTo(100, 100));
  assert.deepEqual(second(351, quick), goTo(110, 100));
  const slow = { ...TOUCH, snapMs: 900 };
  const late = (upAt) => sortAll([fDown(1, 100, 100, 0), fUp(1, 100, 100, 50), fDown(2, 110, 100, upAt - 50), fUp(2, 110, 100, upAt)], slow).outs[3][0];
  assert.deepEqual(late(950), goTo(100, 100));
  assert.deepEqual(late(951), goTo(110, 100));
  // A time that is no count of ms is the 500 ms.
  for (const snapMs of [null, -1, Number.NaN, '300']) {
    assert.deepEqual(second(550, { ...TOUCH, snapMs }), goTo(100, 100), String(snapMs));
    assert.deepEqual(second(551, { ...TOUCH, snapMs }), goTo(110, 100), String(snapMs));
  }
});

test('Touch: one finger moving past 8 px presses where it landed and drags; lifting drops where it is', () => {
  const r = sortAll([fDown(1, 100, 100, 0), fMove(1, 104, 106, 20), fMove(1, 100, 109, 30), fMove(1, 140, 150, 50), fUp(1, 141, 151, 60)], TOUCH);
  assert.deepEqual(r.outs, [
    [ring(100, 100, 300, 450)], [], [UNRING, goTo(100, 100), bDown('left'), goTo(100, 109)], [goTo(140, 150)],
    [goTo(141, 151), bUp('left'), UNRING],
  ]);
  assert.equal(r.st, 'none');
});

test('Touch: a long press rings at the finger, and lifting right-clicks where it landed', () => {
  const r = sortAll([fDown(1, 300, 400, 0), fMove(1, 305, 400, 100), fTick(450), fMove(1, 306, 404, 500), fUp(1, 306, 404, 600)], TOUCH);
  assert.deepEqual(r.outs, [[ring(300, 400, 300, 450)], [], [armed('right')], [], [goTo(300, 400), ...RIGHT, UNRING]]);
});

test('Touch: after a long press, moving past 8 px hovers with no button, and lifting then does nothing', () => {
  const r = sortAll([fDown(1, 300, 400, 0), fTick(450), fMove(1, 308, 400, 500), fMove(1, 309, 400, 510), fMove(1, 330, 420, 520), fUp(1, 330, 420, 600)], TOUCH);
  assert.deepEqual(r.outs, [[ring(300, 400, 300, 450)], [armed('right')], [], [UNRING, goTo(309, 400)], [goTo(330, 420)], []]);
  assert.equal(r.st, 'none');
});

test('a two-finger tap right-clicks, at the pointer in Pad and where the first finger landed in Touch; 450 ms counts, 451 does not', () => {
  const run = (cfg, liftAt) => sortAll([fDown(1, 100, 100, 0), fDown(2, 200, 100, 100), fUp(2, 200, 100, liftAt), fUp(1, 100, 100, liftAt + 10)], cfg);
  const pad = run(PAD, 550);
  assert.deepEqual(pad.outs, [[ring(null, null, 300, 450)], [UNRING], RIGHT, []]);
  assert.equal(pad.st, 'none');
  assert.deepEqual(run(TOUCH, 550).outs[2], [goTo(100, 100), ...RIGHT]);
  assert.deepEqual(run(PAD, 551).outs[2], []);
  assert.deepEqual(run(TOUCH, 551).outs[2], []);
  // The first finger lifting first counts the same, and the other is left spent.
  const first = sortAll([fDown(1, 100, 100, 0), fDown(2, 200, 100, 100), fUp(1, 100, 100, 200)]);
  assert.deepEqual([first.outs[2], first.st], [RIGHT, 'spent']);
});

test('two fingers moving together scroll from where the gesture began: 16 px of the midpoint, not 15', () => {
  const start = [fDown(1, 100, 100, 0), fDown(2, 200, 100, 10)];
  assert.equal(sortAll([...start, fMove(1, 100, 85, 20), fMove(2, 200, 85, 30)]).st, 'two');
  const r = sortAll([...start, fMove(1, 100, 84, 20), fMove(2, 200, 84, 30), fMove(1, 100, 74, 40), fMove(2, 200, 74, 50)]);
  assert.deepEqual(r.outs.slice(2), [[], [], [{ a: 'scroll', dx: 0, dy: -5 }], [{ a: 'scroll', dx: 0, dy: -5 }]]);
  assert.equal(r.st, 'scroll');
});

test('two fingers spreading zoom at 12 % of their first gap or 12 px, the larger; zoom wins when both are past in one step', () => {
  const start = [fDown(1, 100, 100, 0), fDown(2, 200, 100, 10)];
  assert.equal(sortAll([...start, fMove(2, 211, 100, 20)]).st, 'two');
  const r = sortAll([...start, fMove(2, 212, 100, 20), fMove(2, 224, 100, 30), fMove(1, 94, 100, 40)]);
  assert.deepEqual(r.outs.slice(2), [
    [], [{ a: 'zoom', factor: 124 / 112, x: 156, y: 100, dx: 6, dy: 0 }], [{ a: 'zoom', factor: 130 / 124, x: 162, y: 100, dx: -3, dy: 0 }],
  ]);
  // A first gap of 50 px: 12 % is 6 px, so 12 px it is.
  const near = [fDown(1, 100, 100, 0), fDown(2, 150, 100, 10)];
  assert.equal(sortAll([...near, fMove(2, 139, 100, 20)]).st, 'two');
  assert.equal(sortAll([...near, fMove(2, 138, 100, 20)]).st, 'zoom');
  // The gap and the midpoint both past their marks in one step.
  assert.equal(sortAll([...start, fMove(2, 240, 120, 20)]).st, 'zoom');
  // A gap under 12 px makes no factor.
  const tiny = sortAll([fDown(1, 100, 100, 0), fDown(2, 130, 100, 10), fMove(2, 110, 100, 20), fMove(2, 140, 100, 30)]);
  assert.deepEqual(tiny.outs.at(-1), [{ a: 'zoom', factor: 1, x: 105, y: 100, dx: 15, dy: 0 }]);
});

test('a scroll ending at 300 px/s or more flings, capped at 4,000 px/s; slower, it just stops', () => {
  // The midpoint moves `per` px every 10 ms, so `per` times 100 px/s.
  const flick = (per) => {
    const events = [fDown(1, 100, 500, 0), fDown(2, 200, 500, 5), fMove(1, 100, 480, 10), fMove(2, 200, 480, 10)];
    for (let i = 1; i <= 10; i += 1) events.push(fMove(1, 100, 480 - per * i, 10 + 10 * i), fMove(2, 200, 480 - per * i, 10 + 10 * i));
    events.push(fUp(1, 100, 480 - per * 10, 115), fUp(2, 200, 480 - per * 10, 120));
    return sortAll(events);
  };
  const at300 = flick(3);
  assert.deepEqual(at300.outs.slice(-2), [[{ a: 'fling', vx: 0, vy: -300 }], []]);
  assert.equal(at300.st, 'none');
  assert.deepEqual(flick(2.9).outs.at(-2), []);
  const fast = flick(50).outs.at(-2);
  assert.ok(fast.length === 1 && fast[0].a === 'fling' && fast[0].vx === 0 && Math.abs(fast[0].vy + FLING_MOST) < 1e-9, JSON.stringify(fast));
});

test('a third finger pans the view by the fingers\' centre, from two, a scroll or a zoom, with no fling after', () => {
  const r = sortAll([fDown(1, 100, 100, 0), fDown(2, 200, 100, 10), fDown(3, 150, 190, 20), fMove(3, 150, 220, 30), fMove(1, 100, 130, 40),
    fUp(3, 150, 220, 50), fMove(2, 200, 160, 60), fUp(2, 200, 160, 70), fUp(1, 100, 130, 80)]);
  assert.deepEqual(r.outs.slice(2), [[], [{ a: 'pan', dx: 0, dy: 10 }], [{ a: 'pan', dx: 0, dy: 10 }], [], [], [], []]);
  assert.equal(r.st, 'none');
  const fromScroll = sortAll([fDown(1, 100, 500, 0), fDown(2, 200, 500, 5), fMove(1, 100, 460, 10), fMove(2, 200, 460, 12),
    fMove(1, 100, 400, 20), fMove(2, 200, 400, 22), fDown(3, 150, 400, 25), fMove(3, 150, 430, 30), fUp(3, 150, 430, 35),
    fUp(2, 200, 400, 36), fUp(1, 100, 400, 37)]);
  assert.deepEqual(fromScroll.outs[7], [{ a: 'pan', dx: 0, dy: 10 }]);
  assert.equal(fromScroll.out.filter((o) => o.a === 'fling').length, 0);
  assert.equal(sortAll([fDown(1, 100, 100, 0), fDown(2, 200, 100, 10), fMove(2, 260, 100, 20), fDown(3, 150, 300, 30)]).st, 'pan');
});

test('extra fingers during a drag are counted and change nothing; the drag ends when its own finger lifts', () => {
  const pad = sortAll([fDown(1, 100, 100, 0), fTick(450), fDown(2, 300, 300, 500), fMove(2, 350, 300, 510), fMove(1, 110, 100, 520),
    fUp(2, 350, 300, 530), fUp(1, 110, 100, 540)]);
  assert.deepEqual(pad.outs.slice(2), [[], [], [padMove(10, 0, 520)], [], [bUp('left'), UNRING]]);
  assert.equal(pad.st, 'none');
  // Its own finger lifting first: the drop, and the other finger's lift ends the touch.
  const touch = sortAll([fDown(1, 100, 100, 0), fMove(1, 120, 100, 50), fDown(2, 300, 300, 60), fUp(1, 125, 100, 70), fUp(2, 300, 300, 80)], TOUCH);
  assert.deepEqual(touch.outs.slice(-2), [[goTo(125, 100), bUp('left'), UNRING], []]);
  assert.equal(touch.st, 'none');
  // And during a Touch long press: still a right click when its own finger lifts.
  const right = sortAll([fDown(1, 100, 100, 0), fTick(450), fDown(2, 300, 300, 500), fUp(2, 300, 300, 510), fUp(1, 100, 100, 520)], TOUCH);
  assert.deepEqual(right.outs.slice(2), [[], [], [goTo(100, 100), ...RIGHT, UNRING]]);
});

test('a cancel or a reset sends the up of a held button and never a click', () => {
  const drag = [fDown(1, 100, 100, 0), fTick(450)];
  const cancelled = sortAll([...drag, fCancel(1, 100, 100, 500)]);
  assert.deepEqual([cancelled.outs.at(-1), cancelled.st], [[bUp('left'), UNRING], 'none']);
  const reset = sortAll([...drag, RESET]);
  assert.deepEqual([reset.outs.at(-1), reset.st, reset.due], [[bUp('left'), UNRING], 'none', null]);
  for (const cfg of [PAD, TOUCH]) {
    for (const end of [fCancel(1, 100, 100, 100), RESET]) {
      const tap = sortAll([fDown(1, 100, 100, 0), end, fUp(1, 100, 100, 120)], cfg);
      assert.deepEqual([tap.outs.slice(1), tap.st], [[[UNRING], []], 'none'], `${cfg.mode} ${end.type}`);
      const long = sortAll([fDown(1, 100, 100, 0), fTick(450), end, fUp(1, 100, 100, 520)], cfg);
      assert.ok(!long.outs.slice(2).flat().some((o) => o.a === 'down'), `${cfg.mode} ${end.type}: no click`);
    }
  }
  // A cancel of one of two fingers: the rest is spent, and its lift does nothing.
  const two = sortAll([fDown(1, 100, 100, 0), fDown(2, 200, 100, 10), fCancel(2, 200, 100, 20), fUp(1, 100, 100, 30)]);
  assert.deepEqual([two.outs.slice(2), two.st], [[[UNRING], []], 'none']);
  // After a reset the fingers still down are ignored until they lift; a new finger starts afresh.
  const after = sortAll([fDown(1, 100, 100, 0), fDown(2, 200, 100, 10), RESET, fMove(1, 100, 160, 20), fMove(2, 200, 160, 30),
    fUp(1, 100, 160, 40), fDown(3, 50, 50, 50), fUp(2, 200, 160, 60), fUp(3, 50, 50, 100)], TOUCH);
  assert.deepEqual(after.outs.slice(2), [[UNRING], [], [], [], [ring(50, 50, 350, 500)], [], [goTo(50, 50), ...CLICK, UNRING]]);
  assert.equal(after.st, 'none');
});

test('a finger that lands while input is not taken is refused once, makes no click, and can still zoom', () => {
  assert.deepEqual(sortAll([fDown(1, 100, 100, 0), fUp(1, 100, 100, 100)], HELD_PAD).outs, [[], [REFUSED, UNRING]]);
  assert.deepEqual(sortAll([fDown(1, 100, 100, 0), fTick(450), fUp(1, 100, 100, 600)], HELD_TOUCH).outs, [[], [REFUSED], []]);
  assert.deepEqual(sortAll([fDown(1, 100, 100, 0), fMove(1, 120, 100, 50), fMove(1, 140, 100, 60), fUp(1, 140, 100, 70)], HELD_PAD).outs,
    [[], [REFUSED], [], []]);
  // Input taken again before the lift: the touch stays refused.
  assert.deepEqual(sortAll([[fDown(1, 100, 100, 0), HELD_TOUCH], [fUp(1, 100, 100, 100), TOUCH]]).out, [REFUSED, UNRING]);
  // Two fingers: a zoom works, a two-finger tap and a scroll are refused.
  const zoom = sortAll([fDown(1, 100, 100, 0), fDown(2, 200, 100, 10), fMove(2, 230, 100, 20), fMove(2, 260, 100, 30), fUp(2, 260, 100, 40),
    fUp(1, 100, 100, 50)], HELD_PAD);
  assert.deepEqual(zoom.outs.slice(2), [[], [{ a: 'zoom', factor: 160 / 130, x: 165, y: 100, dx: 15, dy: 0 }], [], []]);
  assert.deepEqual(sortAll([fDown(1, 100, 100, 0), fDown(2, 200, 100, 10), fUp(2, 200, 100, 100), fUp(1, 100, 100, 110)], HELD_PAD).out,
    [UNRING, REFUSED]);
  const scroll = sortAll([fDown(1, 100, 100, 0), fDown(2, 200, 100, 10), fMove(1, 100, 80, 20), fMove(2, 200, 80, 30), fMove(1, 100, 60, 40)], HELD_PAD);
  assert.deepEqual([scroll.outs.slice(2), scroll.st], [[[], [REFUSED], []], 'spent']);
});

test('Touch: a finger landing far outside the picture does nothing by itself, says nothing, and can still zoom', () => {
  assert.deepEqual(sortAll([fDown(1, 5, 5, 0, false), fUp(1, 5, 5, 100)], TOUCH).outs, [[], [UNRING]]);
  assert.deepEqual(sortAll([fDown(1, 5, 5, 0, false), fTick(450), fUp(1, 5, 5, 600)], TOUCH).out, []);
  assert.deepEqual(sortAll([fDown(1, 5, 5, 0, false), fMove(1, 30, 5, 50), fUp(1, 30, 5, 60)], TOUCH).out, []);
  assert.deepEqual(sortAll([fDown(1, 5, 5, 0, false), fDown(2, 100, 5, 10), fUp(2, 100, 5, 100)], TOUCH).out, [UNRING]);
  assert.equal(sortAll([fDown(1, 5, 5, 0, false), fDown(2, 100, 5, 10), fMove(2, 130, 5, 20)], TOUCH).st, 'zoom');
  // Pad doesn't read `near`: it clicks where the pointer is.
  assert.deepEqual(sortAll([fDown(1, 5, 5, 0, false), fUp(1, 5, 5, 100)], PAD).outs[1], [...CLICK, UNRING]);
});

test('the sorter ignores a finger it never saw, a second down of the same finger, and events it can\'t read', () => {
  const r = sortAll([fMove(9, 1, 1, 0), fUp(9, 1, 1, 1), fCancel(9, 1, 1, 2), fDown(1, 100, 100, 10), fDown(1, 100, 100, 20), fUp(7, 0, 0, 30)]);
  assert.deepEqual(r.outs, [[], [], [], [ring(null, null, 310, 460)], [], []]);
  assert.equal(r.st, 'one');
  for (const ev of [null, undefined, 5, {}, { type: 'wiggle', at: 1 }]) {
    const x = sortTouch(SORT_START, ev, PAD);
    assert.deepEqual([x.out, x.state.st, x.due], [[], 'none', null]);
  }
});

test('property: in random touches in both modes, buttons pair up, nothing is pressed while input is not taken, and none is left held', () => {
  for (let seed = 1; seed <= 400; seed += 1) {
    const rand = random(seed);
    const mode = rand() < 0.5 ? 'pad' : 'touch';
    let accepts = true;
    let state = SORT_START;
    let at = 0;
    let cancelled = false;
    const fingers = new Map();
    const held = new Set();
    const apply = (ev) => {
      // A cancel of a finger left over from before a reset is not this touch's.
      const ours = state.fingers.some((p) => p.id === ev.id);
      const r = sortTouch(deepFreeze(state), ev, { mode, accepts });
      state = r.state;
      for (const o of r.out) {
        if (o.a === 'down') {
          assert.ok(!held.has(o.b), `seed ${seed}: a down of ${o.b}, held`);
          assert.ok(accepts && !cancelled, `seed ${seed}: a down while input is not taken, or after a cancel`);
          held.add(o.b);
        } else if (o.a === 'up') {
          assert.ok(held.has(o.b), `seed ${seed}: an up of ${o.b}, not held`);
          held.delete(o.b);
        }
      }
      if (ev.type === 'cancel' && ours) cancelled = true;
      if (state.st === 'none') cancelled = false;
    };
    for (let step = 0; step < 80; step += 1) {
      at += Math.floor(rand() * 250);
      const roll = rand();
      const ids = [...fingers.keys()];
      const id = ids[Math.floor(rand() * ids.length)];
      if (roll < 0.25 && fingers.size < 4) {
        const fresh = 1 + Math.floor(rand() * 6);
        if (!fingers.has(fresh)) {
          const p = { x: rand() * 400, y: rand() * 400 };
          fingers.set(fresh, p);
          apply({ type: 'down', id: fresh, ...p, at, near: rand() < 0.8 });
        }
      } else if (roll < 0.6 && ids.length) {
        const p = fingers.get(id);
        p.x += (rand() - 0.5) * 60;
        p.y += (rand() - 0.5) * 60;
        apply({ type: 'move', id, ...p, at });
      } else if (roll < 0.85 && ids.length) {
        apply({ type: 'up', id, ...fingers.get(id), at });
        fingers.delete(id);
      } else if (roll < 0.9 && ids.length) {
        apply({ type: 'cancel', id, ...fingers.get(id), at });
        fingers.delete(id);
      } else if (roll < 0.95) {
        apply({ type: 'tick', at });
      } else {
        // The page sends a reset when input stops being taken.
        accepts = !accepts;
        if (!accepts) apply({ type: 'reset' });
      }
      if (fingers.size === 0) assert.deepEqual([...held], [], `seed ${seed}: held with no finger down`);
    }
    for (const [id, p] of fingers) apply({ type: 'up', id, ...p, at: (at += 10) });
    assert.deepEqual([[...held], state.st], [[], 'none'], `seed ${seed}`);
  }
});

// ---- Pointing: the Pad curve, the scroll and the slide after a fling --------------
// "Pad: the acceleration curve" and "Scroll" in the stage 2 design.

const near = (got, want, what) => assert.ok(Math.abs(got - want) < 1e-9, `${what}: ${want} wanted, got ${got}`);

test('the pointing figures are the design\'s starting values', () => {
  assert.deepEqual(PAD_CURVE, { speeds: [0, 60, 300, 1200], gains: [0.6, 0.6, 1.0, 3.0] });
  assert.ok(Object.isFrozen(PAD_CURVE) && Object.isFrozen(PAD_CURVE.speeds) && Object.isFrozen(PAD_CURVE.gains));
  assert.equal(PAD_SPEED_WINDOW_MS, 50);
  assert.equal(PAD_SPAN_LEAST_MS, 8);
  assert.deepEqual(PAD_START, { samples: [], lastAt: null, rx: 0, ry: 0 });
  assert.equal(NOTCH_PX, 100);
  assert.equal(NOTCH_UNITS, 120);
});

test('gainAt: 0.6 up to 60 px/s, 1.0 at 300, 3.0 at 1,200, straight lines between and flat beyond', () => {
  const cases = [[-5, 0.6], [0, 0.6], [30, 0.6], [60, 0.6], [180, 0.8], [300, 1.0], [750, 2.0], [1200, 3.0], [5000, 3.0], [NaN, 0.6]];
  for (const [speed, gain] of cases) near(gainAt(speed), gain, `${speed} px/s`);
});

test('padStep: a slow finger moves the pointer less than itself, a fast one more, and the scale divides', () => {
  // A sample every 8 ms, as a touch screen's coalesced samples come: 0.4 px each is 50 px/s.
  let pad = PAD_START;
  let sum = 0;
  for (let i = 1; i <= 25; i += 1) {
    const r = padStep(pad, 0.4, 0, i * 8, 1);
    assert.deepEqual(Object.keys(r).sort(), ['pad', 'x', 'y']);
    assert.ok(Number.isInteger(r.x) && Number.isInteger(r.y), 'whole desktop px, the rest carried');
    pad = r.pad;
    sum += r.x;
  }
  near(sum + pad.rx, 6, '10 px at 0.6');
  // 20 px every 10 ms is 2,000 px/s: past the curve's end, so 3.0.
  const stroke = (scale) => {
    let p = PAD_START;
    let r = null;
    for (let i = 1; i <= 6; i += 1) {
      r = padStep(p, 20, -10, 1000 + i * 10, scale);
      p = r.pad;
    }
    return r;
  };
  assert.deepEqual([stroke(1).x, stroke(1).y], [60, -30]);
  assert.deepEqual([stroke(2).x, stroke(2).y], [30, -15], 'twice the scale, half the desktop px');
  assert.deepEqual([stroke(0.25).x, stroke(0.25).y], [240, -120]);
});

test('padStep: the speed is the last 50 ms of path over the time they span, and a step alone counts as 8 ms', () => {
  // A step with none before it in the window: 2 px over 8 ms is 250 px/s, a gain of 0.6 + 190/240 x 0.4.
  const one = padStep(PAD_START, 2, 0, 500, 1);
  near(one.x + one.pad.rx, 2 * (0.6 + (190 / 240) * 0.4), 'the first step');
  // A rest inside the window still times from the last sample: 2 px over 40 ms and the first 8,
  // 41.7 px/s, which is slow. The first step was 125 px/s.
  const firstStep = padStep(PAD_START, 1, 0, 100, 1);
  near(firstStep.x + firstStep.pad.rx, 0.6 + (65 / 240) * 0.4, 'the step before the rest');
  const rest = padStep(firstStep.pad, 1, 0, 140, 1);
  near(rest.x + rest.pad.rx - firstStep.pad.rx, 0.6, 'the step after the rest');
  // A stroke made later through the same pad is timed as a fresh one.
  const strokeOf = (pad, t0) => {
    let p = pad;
    const xs = [];
    for (let i = 1; i <= 6; i += 1) {
      const r = padStep(p, 16, 0, t0 + i * 8, 1);
      p = r.pad;
      xs.push(r.x);
    }
    return { pad: p, xs };
  };
  const first = strokeOf(PAD_START, 0);
  assert.deepEqual(strokeOf(first.pad, 2000).xs, strokeOf(PAD_START, 2000).xs, 'a sample from 2 s ago times nothing');
  assert.deepEqual(first.xs, [48, 48, 48, 48, 48, 48], '2,000 px/s has its full gain from the first step');
});

test('padStep: no fraction is ever lost, in any direction and at any scale', () => {
  // Two strokes of random steps: one always under 60 px/s, where the gain is 0.6 whatever the
  // speed, and one always over 1,200 px/s, where it is 3.0. So what each step is worth is known.
  for (const [seed, perMs, gain] of [[21, 0.05, 0.6], [22, 1.3, 3.0]]) {
    const next = random(seed);
    let pad = PAD_START;
    let at = 0;
    const got = { x: 0, y: 0 };
    const want = { x: 0, y: 0 };
    for (let i = 0; i < 2000; i += 1) {
      const gap = 1 + Math.floor(next() * 30);
      at += gap;
      // The path a step may have at this speed: over its gap, or 8 ms for the first.
      const length = perMs * (i === 0 ? PAD_SPAN_LEAST_MS : gap);
      const angle = next() * 2 * Math.PI;
      const dx = length * Math.cos(angle);
      const dy = length * Math.sin(angle);
      const scale = 0.25 + next() * 3;
      const r = padStep(pad, dx, dy, at, scale);
      got.x += r.x;
      got.y += r.y;
      want.x += (dx * gain) / scale;
      want.y += (dy * gain) / scale;
      pad = r.pad;
      assert.ok(Math.abs(pad.rx) < 1 && Math.abs(pad.ry) < 1, 'less than a pixel is carried');
    }
    assert.ok(Math.abs(got.x + pad.rx - want.x) < 1e-6 && Math.abs(got.y + pad.ry - want.y) < 1e-6, `seed ${seed}`);
  }
});

test('padStep: with no scale, or a step that is no number, the pointer doesn\'t move and nothing is carried', () => {
  for (const scale of [0, -1, NaN, undefined, Infinity]) {
    const r = padStep(PAD_START, 10, 10, 100, scale);
    assert.deepEqual([r.x, r.y, r.pad.rx, r.pad.ry], [0, 0, 0, 0], `scale ${scale}`);
  }
  const r = padStep(PAD_START, NaN, 5, 100, 1);
  assert.equal(r.x, 0);
  assert.ok(Number.isInteger(r.y) && r.y !== 0);
  assert.deepEqual(padStep(undefined, 1, 0, 100, 1).pad.lastAt, 100, 'a missing pad is a fresh one');
  // The pad given is never written to.
  const pad = structuredClone(PAD_START);
  padStep(pad, 30, 30, 100, 1);
  assert.deepEqual(pad, PAD_START);
});

test('wheelUnits: content follows the fingers, a notch for each 100 desktop px, whole units and the rest carried', () => {
  // 100 desktop px at scale 1 is one notch; at scale 0.5 the same 100 screen px are 200 desktop px.
  assert.deepEqual(wheelUnits(100, 1, 0), { units: 120, carry: 0 });
  assert.deepEqual(wheelUnits(100, 0.5, 0), { units: 240, carry: 0 });
  assert.deepEqual(wheelUnits(-50, 1, 0), { units: -60, carry: 0 });
  // 1 px is 1.2 units: 1 now, 0.2 carried; five such steps are 6 units in all.
  let carry = 0;
  let sum = 0;
  for (let i = 0; i < 5; i += 1) {
    const r = wheelUnits(1, 1, carry);
    assert.ok(Number.isInteger(r.units));
    sum += r.units;
    carry = r.carry;
  }
  assert.equal(sum, 6);
  near(carry, 0, 'nothing left over');
  // The same backwards, with no negative zero.
  const back = wheelUnits(-0.5, 1, 0);
  assert.ok(Object.is(back.units, 0));
  near(back.carry, -0.6, 'the carry keeps its sign');
  // No scale or no number: nothing goes, and the carry stays.
  for (const [px, scale] of [[10, 0], [10, NaN], [NaN, 1], [10, -2]]) assert.deepEqual(wheelUnits(px, scale, 0.3), { units: 0, carry: 0.3 });
  assert.deepEqual(wheelUnits(10, 1, undefined), { units: 12, carry: 0 }, 'a missing carry is none');
});

test('flingStep: the speed falls as e^(-t/tau), the slide is what that speed covers, and it stops under FLING_STOP', () => {
  const one = flingStep({ vx: 1000, vy: -500 }, FLING_TAU_MS);
  near(one.vx, 1000 / Math.E, 'vx after tau');
  near(one.vy, -500 / Math.E, 'vy after tau');
  near(one.dx, 1000 * (FLING_TAU_MS / 1000) * (1 - 1 / Math.E), 'the slide in x');
  near(one.dy, -500 * (FLING_TAU_MS / 1000) * (1 - 1 / Math.E), 'the slide in y');
  assert.equal(one.done, false);
  let v = { vx: 0, vy: -2000 };
  let travel = 0;
  let frames = 0;
  for (;;) {
    const s = flingStep(v, 16);
    travel += s.dy;
    frames += 1;
    v = s;
    if (s.done) break;
    assert.ok(frames < 1000);
  }
  assert.ok(Math.hypot(v.vx, v.vy) < FLING_STOP);
  const whole = -2000 * (FLING_TAU_MS / 1000);
  assert.ok(travel < 0 && travel > whole && travel < whole * 0.95, `most of the way: ${travel} of ${whole}`);
  assert.equal(flingStep({ vx: 0, vy: 0 }, 16).done, true);
  assert.equal(flingStep({ vx: NaN, vy: 0 }, 16).done, true, 'a speed that is no number stops');
  assert.deepEqual(flingStep({ vx: 100, vy: 0 }, NaN), { vx: 100, vy: 0, dx: 0, dy: 0, done: false }, 'no time, no slide');
});

// ---- The stand-in helper -----------------------------------------------------

test('the stand-in helper gives exactly the calls and the answer of every step of inp.runs', () => {
  const runs = VECTORS.inp.runs;
  assert.ok(runs.length >= 16);
  for (const run of runs) {
    const want = run.steps.map((step) => ({ gives: step.gives ?? null, calls: step.calls, answer: step.answer ?? null }));
    const gave = playRun(run);
    assert.equal(gave.length, want.length, run.why);
    for (const [i, step] of gave.entries()) assert.deepEqual(step, want[i], `${run.why}: step ${i}`);
  }
});

test('the stand-in helper keeps to what it models: the keyboard\'s window must let a read count', () => {
  const helper = standInHelper();
  helper.begin({ grant: 1, epoch: 1, w: 1920, h: 1080, can: { ptr: true, key: true, txt: true } }, 0);
  for (const keyboard of ['admin', 'unknown', 'desktop', 'nowindow']) {
    assert.throws(() => helper.checks({ at: 'normal', keyboard }), /not modelled/);
  }
  helper.checks({ at: 'admin', keyboard: 'own' });
  assert.throws(() => helper.begin({ grant: 1, epoch: 1, w: 1920, h: 1080, can: { ptr: true, key: true, txt: true } }, 10), /numbers/);
});

// ---- The fuzz: the page's real sender and the stand-in helper over a bad network -------

test('the recordings: five made by code and the live text of the keyboard trace, each ending with a drag held', () => {
  assert.deepEqual(RECORDINGS.map((r) => r.name), ['pattern', 'gestures', 'phrases', 'changes', 'keys', 'keyboard-A']);
  for (const r of RECORDINGS) {
    assert.ok(r.steps.length > 20 && r.steps.every((s, i) => Number.isInteger(s.at) && (i === 0 || s.at >= r.steps[i - 1].at)), r.name);
    assert.ok(r.steps[0].helper?.begin && r.end > r.steps.at(-1).at, r.name);
    const items = r.steps.flatMap((s) => s.input ?? []);
    const last = items.filter((item) => item.type === 'button').at(-1);
    assert.deepEqual([last.button, last.down], ['left', true], `${r.name} ends with a drag held`);
    // No desktop place from a real desktop and no text the owner chose: the made-up 1920 by 1080, or 1280 by 720.
    for (const s of r.steps.filter((s) => s.helper?.begin)) assert.ok([1920, 1280].includes(s.helper.begin.w), r.name);
  }
  const trace = RECORDINGS.at(-1).steps.flatMap((s) => s.input ?? []).filter((item) => item.type === 'text');
  assert.ok(trace.length >= 40, `${trace.length} text changes from the trace`);
  assert.ok(trace.some((item) => item.back > 0) && trace.some((item) => item.text.includes('\xB7')));
});

test('the keyboard-A recording is what the page\'s own typedStep gives for the trace\'s Live steps, in order', () => {
  const given = [];
  for (const s of LIVE) {
    let state = TYPED_START;
    for (const { ev } of liveEvents(s)) {
      const r = typedStep(state, ev);
      given.push(...r.out);
      state = r.state;
    }
  }
  const recorded = RECORDINGS.at(-1).steps.flatMap((s) => s.input ?? []);
  const drag = recorded.findIndex((item) => item.type === 'button');
  assert.deepEqual(recorded.slice(0, drag), given);
  // The keys the page sends on its own are in it: a Backspace on an empty tail, an Enter.
  assert.ok(given.some((item) => item.type === 'key' && item.key === 'Backspace'));
  assert.ok(given.some((item) => item.type === 'key' && item.key === 'Enter'));
});

test('the keys recording is the key row worked through modsAfter, lockMoves, chordOf and typedItems', () => {
  const steps = RECORDINGS.find((r) => r.name === 'keys').steps.filter((s) => s.input);
  const sent = (...items) => steps.some((s) => isDeepStrictEqual(s.input, items));
  // Ctrl armed, then z from the box: one chord in one step, and Ctrl is used.
  assert.ok(sent(keyDown(CTRL), chr('z'), keyUp(CTRL)));
  // Shift locked goes down by itself; a character then goes as a character key, and Esc with Ctrl
  // armed leaves the locked Shift out of its chord, as the Task Manager chip will.
  assert.ok(sent(keyDown(SHIFT)) && sent(chr('t')) && sent(chr('h')));
  assert.ok(sent(keyDown(CTRL), tapKey('Escape'), keyUp(CTRL)));
  // Alt locked, Tab, Tab, unlocked: the window switcher.
  assert.ok(sent(keyDown(ALT)) && sent(tapKey('Tab')) && sent(keyUp(ALT)));
  // A swiped word and a Backspace with Ctrl armed; Win with l, which the helper refuses.
  assert.ok(sent(keyDown(CTRL), chr('h'), keyUp(CTRL), change(0, 'ello ')));
  assert.ok(sent(keyDown(CTRL), tapKey('Backspace'), keyUp(CTRL)));
  assert.ok(sent(keyDown(WIN), chr('l'), keyUp(WIN)));
  // Ctrl locked: a character key, and an emoji as text, which the helper refuses.
  assert.ok(sent(keyDown(CTRL)) && sent(chr('x')) && sent(change(0, '\u{1F600}')) && sent(keyUp(CTRL)));
  // A paste of 300 characters with line breaks, and a Compose line with its Enter.
  const paste = steps.flatMap((s) => s.input).find((item) => item.type === 'text' && item.text.length === 300);
  assert.ok(paste && paste.text.includes('\n'));
  assert.ok(sent(change(0, 'the quick brown fox'), tapKey('Enter')));
  // The arrow held with Shift locked: a tap, then one every 50 ms from 400 ms, with nothing held between.
  const arrows = steps.filter((s) => isDeepStrictEqual(s.input, [tapKey('ArrowRight')])).map((s) => s.at);
  assert.deepEqual(arrows.map((t) => t - arrows[0]), [0, ...Array.from({ length: 13 }, (_, i) => 400 + 50 * i)]);
  // It ends with Shift locked: Shift's down is the last of the modifiers' moves.
  const moves = steps.flatMap((s) => s.input).filter((item) => item.type === 'key' && item.action !== 'tap');
  assert.deepEqual(moves.at(-1), keyDown(SHIFT));
});

test('the network: a seed gives the same run every time, and another seed another', () => {
  const [pattern] = RECORDINGS;
  const once = playSeed(pattern, 7);
  assert.deepEqual(playSeed(pattern, 7).run, once.run);
  assert.notDeepEqual(playSeed(pattern, 8).run, once.run);
});

for (const recording of RECORDINGS) {
  test(`fuzz: ${recording.name}, ${SEEDS} seeds: nothing stuck, doubled, made up or old, every event once when the last packet came, the caps kept`, () => {
    const seen = { lost: 0, repeated: 0, late: 0, stale: 0, released: 0, once: 0, refusedByCap: 0, applied: 0 };
    for (let seed = 1; seed <= SEEDS; seed += 1) {
      const played = playSeed(recording, seed);
      assert.deepEqual(played.faults, [], `${recording.name}, seed ${seed}`);
      for (const name of Object.keys(seen)) seen[name] += played.seen[name];
    }
    // The network did what the design asks of it, and the checks had something to check.
    for (const name of ['lost', 'repeated', 'late', 'released', 'applied']) assert.ok(seen[name] > 0, `${recording.name}: ${name}`);
    assert.ok(seen.once >= SEEDS * 0.8, `${recording.name}: every event once was checked in ${seen.once} seeds`);
    if (recording.name === 'changes') assert.ok(seen.stale > 0, 'late packets from an older epoch');
    if (recording.name === 'gestures') assert.ok(seen.refusedByCap > 0, 'the key row past the cap');
  });
}

test('the checks catch what they are for: a helper that applies a repeat, or forgets to let go, fails the fuzz at once', () => {
  const [pattern] = RECORDINGS;
  const doubled = playSeed(pattern, 3, { fault: 'repeat' });
  assert.ok(doubled.faults.some((f) => /doubled|twice/.test(f)), doubled.faults.join('; '));
  const stuck = playSeed(pattern, 3, { fault: 'silence' });
  assert.ok(stuck.faults.some((f) => /stuck/.test(f)), stuck.faults.join('; '));
});

// ---- The replay across the two programs -------------------------------------------

test('a replay file holds each seed\'s run in the shared vectors\' form, with the calls and answers the stand-in helper gave', () => {
  const changes = RECORDINGS.find((r) => r.name === 'changes');
  const file = replayFile(changes, [1, 2]);
  assert.equal(file.recording, 'changes');
  assert.deepEqual(file.runs.map((run) => run.seed), [1, 2]);
  for (const run of file.runs) {
    const kinds = new Set(run.steps.map((step) => Object.keys(step).filter((k) => k !== 'at')[0]));
    assert.deepEqual([...kinds].sort(), ['begin', 'end', 'packet', 'suspend', 'tick']);
    assert.ok(run.steps.every((step, i) => Number.isInteger(step.at) && (i === 0 || step.at >= run.steps[i - 1].at)));
    // Played again into a fresh stand-in helper, the run gives its own calls and answers back.
    const gave = playRun(run);
    assert.deepEqual(gave.flatMap((step) => step.calls), run.calls);
    assert.deepEqual(gave.map((step) => step.answer).filter(Boolean), run.answers);
    assert.ok(run.calls.length > 10 && run.answers.length > 10);
  }
});

test('the replay across the two programs: every seed of every recording goes into RIGWAKE_SCREEN_REPLAY_DIR for the helper\'s gate',
  { skip: process.env.RIGWAKE_SCREEN_REPLAY_DIR ? false : 'screen.ps1 test sets RIGWAKE_SCREEN_REPLAY_DIR' }, () => {
    const written = writeReplays(process.env.RIGWAKE_SCREEN_REPLAY_DIR);
    assert.deepEqual(written, RECORDINGS.map((r) => ({ name: r.name, runs: SEEDS })));
  });
