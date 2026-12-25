// The fuzz's recordings: timed input in the page's sender's own vocabulary (place, button, wheel,
// key, chr, text, rel), and the helper's side of control (an epoch begins, control is suspended,
// the grant ends). Test data only. Design: "Fuzzed replays" in
// docs/superpowers/specs/2026-12-11-rigwake-screen-stage2-design.md.
// Five are made by code here, the same every run, as the helper's replay.rs makes its own:
// pattern, gestures, phrases, changes and keys. keys is made through the page's own rules for the
// key row (modsAfter, lockMoves, chordOf and typedItems), so the replay carries chords. The sixth
// is the live text of proof 2's keyboard trace (keyboard-A.txt, in this folder): each event the
// hidden box saw in the live steps, handed to the page's own typedStep, and what it gave, at the
// event's time.
// None holds a place from a real desktop or text the owner chose: the desktop is a made-up
// 1920 by 1080 (1280 by 720 after a size change), and the trace's text is the fixed phrases and dots.
// Every recording ends with a drag still held, so the end of the stream must let go of it.
import {
  TYPED_START, typedStep, MOD_KEYS, MODS_OFF, KEY_REPEAT_AFTER_MS, KEY_REPEAT_EVERY_MS,
  modsAfter, lockMoves, chordOf, typedItems, pasteCheck,
} from '../../../../wake/app/screen-input.js';
import { TRACE_TEXT, readTrace, liveEvents } from '../trace.mjs';

const W = 1920;
const H = 1080;
const ALL = Object.freeze({ ptr: true, key: true, txt: true });
/** The phone's first input waits this long for control to reach it. */
const SETTLE_MS = 500;

const begin = (at, grant, epoch, w = W, h = H) => ({ at, helper: { begin: { grant, epoch, w, h, can: ALL } } });
const place = (x, y) => ({ type: 'place', x: Math.round(x), y: Math.round(y) });
const button = (name, down, x, y) => ({ type: 'button', button: name, down, x: Math.round(x), y: Math.round(y) });
const wheel = (dx, dy, x, y) => ({ type: 'wheel', dx, dy, x, y });
const key = (name, action, count) => ({ type: 'key', key: name, action, ...(count === undefined ? {} : { count }) });
const chr = (char) => ({ type: 'chr', char });
const text = (back, typed) => ({ type: 'text', back, text: typed });

/** A list of steps, kept in time order as they are added. */
function script() {
  const steps = [];
  const add = (at, ...items) => steps.push({ at: Math.round(at), input: items });
  return { steps, add, helper: (step) => steps.push(step), sorted: () => steps.sort((a, b) => a.at - b.at) };
}

/** A tap of `name` at x, y: down, then up 60 ms later. Gives when it ends. */
function tap(s, at, x, y, name = 'left') {
  s.add(at, button(name, true, x, y));
  s.add(at + 60, button(name, false, x, y));
  return at + 60;
}

/** A drag from one place to another in `ms`, a place every 16 ms; the up only if `lift`. */
function drag(s, at, [x0, y0], [x1, y1], ms, lift = true) {
  s.add(at, button('left', true, x0, y0));
  let t = 16;
  for (; t < ms; t += 16) s.add(at + t, place(x0 + ((x1 - x0) * t) / ms, y0 + ((y1 - y0) * t) / ms));
  if (lift) s.add(at + ms, button('left', false, x1, y1));
  return at + ms;
}

/** A Pad stroke: the pointer alone, a place every 16 ms along an arc. */
function stroke(s, at, [cx, cy], radius, ms) {
  for (let t = 0; t <= ms; t += 16) {
    const a = (t / ms) * Math.PI;
    s.add(at + t, place(cx + radius * Math.cos(a), cy + radius * Math.sin(a)));
  }
  return at + ms;
}

/** Typed live: one change for each character, `every` ms apart. */
function typeLive(s, at, phrase, every = 110) {
  for (const [i, c] of [...phrase].entries()) s.add(at + i * every, text(0, c));
  return at + phrase.length * every;
}

/** Taps on the nine targets, a double tap, drags, the other buttons. */
function pattern() {
  const s = script();
  s.helper(begin(0, 1, 1));
  let at = SETTLE_MS;
  for (let j = 1; j <= 3; j += 1) {
    for (let i = 1; i <= 3; i += 1) {
      s.add(at, place((W * i) / 4 - 40, (H * j) / 4 - 30));
      at = tap(s, at + 120, (W * i) / 4, (H * j) / 4) + 180;
    }
  }
  at = tap(s, at, 700, 500) + 60;
  at = tap(s, at, 702, 501) + 300;
  at = drag(s, at, [300, 300], [900, 700], 400) + 200;
  at = drag(s, at, [1500, 200], [200, 900], 600) + 200;
  at = tap(s, at, 1000, 600, 'right') + 200;
  at = tap(s, at, 1000, 600, 'middle') + 200;
  at = drag(s, at, [100, 100], [600, 400], 300, false);
  return { name: 'pattern', about: 'taps on the nine targets, a double tap, drags, the other buttons', steps: s.sorted(), end: at + 100 };
}

/** Pad strokes, the wheel at the page's pace and faster, a long press, a key row repeat past the cap. */
function gestures() {
  const s = script();
  s.helper(begin(0, 1, 1));
  let at = stroke(s, SETTLE_MS, [960, 540], 300, 800) + 100;
  for (let t = 0; t < 320; t += 16) s.add(at + t, wheel(0, -40, 960, 540));
  at += 400;
  // Faster than the page's pace: ten steps in one go, then more 2 ms apart.
  s.add(at, ...Array.from({ length: 10 }, () => wheel(0, 120, 960, 540)));
  for (let t = 2; t <= 40; t += 2) s.add(at + t, wheel(30, -60, 961, 541));
  at += 200;
  at = stroke(s, at, [500, 500], 120, 400) + 100;
  s.add(at, button('left', true, 800, 300));
  at += 600;
  s.add(at, button('left', false, 800, 300));
  at += 200;
  // The key row's Backspace held: a tap every 4 ms for 640 ms, past the presses' cap.
  for (let t = 0; t < 640; t += 4) s.add(at + t, key('Backspace', 'tap'));
  at += 800;
  for (let i = 0; i < 6; i += 1) s.add(at + i * 40, key('ArrowDown', 'tap', 4));
  at += 400;
  at = stroke(s, at, [1200, 700], 200, 300) + 100;
  at = drag(s, at, [400, 800], [1400, 200], 500, false);
  return { name: 'gestures', about: 'Pad strokes, the wheel at the page\'s pace and faster, a long press, a key row repeat past the cap', steps: s.sorted(), end: at + 100 };
}

/** Fixed phrases typed live, one as a Compose line, Backspaces, and shortcuts. */
function phrases() {
  const s = script();
  s.helper(begin(0, 1, 1));
  let at = tap(s, SETTLE_MS, 600, 400) + 200;
  at = typeLive(s, at, 'hello world') + 200;
  s.add(at, text(5, ''));
  at = typeLive(s, at + 150, 'there') + 300;
  // A Compose line: the whole line at once, with its Enter.
  s.add(at, text(0, 'the quick brown fox\n'));
  at += 400;
  // Shortcuts: Ctrl+C, Ctrl+V, Alt+Tab, Win+L (refused), and text while Ctrl is held (refused).
  for (const c of ['c', 'v']) {
    s.add(at, key('ControlLeft', 'down'));
    s.add(at + 40, chr(c));
    s.add(at + 90, key('ControlLeft', 'up'));
    at += 250;
  }
  s.add(at, key('AltLeft', 'down'));
  s.add(at + 40, key('Tab', 'tap'));
  s.add(at + 100, key('AltLeft', 'up'));
  at += 250;
  s.add(at, key('MetaLeft', 'down'));
  s.add(at + 40, chr('l'));
  s.add(at + 90, key('MetaLeft', 'up'));
  at += 250;
  s.add(at, key('ControlLeft', 'down'));
  s.add(at + 40, text(0, 'x'));
  s.add(at + 90, key('ControlLeft', 'up'));
  at += 250;
  s.add(at, key('ShiftLeft', 'down'));
  s.add(at + 40, chr('a'), chr('b'));
  s.add(at + 90, key('ShiftLeft', 'up'));
  at += 250;
  at = typeLive(s, at, 'ok', 60) + 200;
  at = drag(s, at, [200, 200], [500, 300], 300, false);
  return { name: 'phrases', about: 'fixed phrases typed live, one as a Compose line, Backspaces and shortcuts', steps: s.sorted(), end: at + 100 };
}

/** A size change mid-drag, a suspension with Shift held, the grant's end mid-drag and a new grant, a rel, text, a scroll. */
function changes() {
  const s = script();
  s.helper(begin(0, 1, 1));
  let at = SETTLE_MS;
  drag(s, at, [400, 300], [1600, 900], 800);
  s.helper(begin(at + 400, 1, 2, 1280, 720));
  at += 1100;
  at = drag(s, at, [300, 300], [700, 500], 300) + 200;
  s.add(at, key('ShiftLeft', 'down'));
  s.add(at + 100, chr('a'));
  s.helper({ at: at + 300, helper: { suspend: 'not_live' } });
  s.add(at + 400, chr('b'));
  s.helper(begin(at + 900, 1, 3, 1280, 720));
  at += 1500;
  s.add(at, key('ShiftLeft', 'up'));
  at = tap(s, at + 100, 640, 360) + 200;
  drag(s, at, [100, 100], [1000, 600], 700);
  s.helper({ at: at + 350, helper: { end: 'ended' } });
  s.helper(begin(at + 900, 2, 4));
  at += 1500;
  s.add(at, button('right', true, 900, 500));
  s.add(at + 40, key('ControlLeft', 'down'));
  s.add(at + 80, { type: 'rel' });
  at += 200;
  s.add(at, text(0, 'ok'));
  at += 200;
  for (let t = 0; t < 160; t += 16) s.add(at + t, wheel(0, -120, 900, 500));
  at += 300;
  at = drag(s, at, [800, 800], [300, 300], 400, false);
  return {
    name: 'changes',
    about: 'a size change mid-drag, a suspension with Shift held, the grant\'s end mid-drag and a new grant, a rel, text, a scroll',
    steps: s.sorted(),
    end: at + 100,
  };
}

/** 300 characters of paste: fixed phrases line by line, over and over, each line ended by a line break. */
function paste() {
  const lines = ['hello world', 'the quick brown fox', 'ok'];
  let all = '';
  for (let i = 0; all.length < 300; i += 1) all += `${lines[i % lines.length]}\n`;
  const typed = all.slice(0, 300);
  if (pasteCheck(typed).verdict !== 'ask') throw new Error('the paste must be one the page asks about');
  return typed;
}

/**
 * The key row as the page works it: the modifiers kept as the reducer keeps them, each tap through
 * modsAfter and what it sends through lockMoves; what the box gives through typedItems; a key-row
 * key through chordOf. A use turns the armed ones off; the PC letting go turns the locked ones off.
 */
function keyRow(s) {
  let mods = { mods: MODS_OFF, modAt: 0 };
  const used = (armed) => {
    if (armed) mods = modsAfter(mods, { type: 'used' });
  };
  return {
    tap(at, m) {
      const next = modsAfter(mods, { type: 'tap', m, at });
      const moves = lockMoves(mods.mods, next.mods);
      if (moves.length > 0) s.add(at, ...moves);
      mods = next;
    },
    typed(at, ...out) {
      const r = typedItems(out, mods.mods);
      if (r.items.length > 0) s.add(at, ...r.items);
      used(r.used);
    },
    key(at, name) {
      s.add(at, ...chordOf(mods.mods, key(name, 'tap', 1)));
      used(mods.mods.includes('a'));
    },
    letGo() {
      mods = modsAfter(mods, { type: 'let_go', keys: MOD_KEYS });
    },
  };
}

/**
 * The keyboard of step 3, as the page sends it: Ctrl armed then z; Shift locked, letters, and the
 * Task Manager chord with Ctrl armed, which leaves the locked Shift down; Alt locked with Tab, Tab;
 * a swiped word and a Backspace with Ctrl armed; Win with l; Ctrl locked with a letter and an emoji;
 * a paste with line breaks and, while it waits for its pace, a Compose line with its Enter and a
 * chord behind them; an arrow held with Shift locked; a paste and rel, twice; and Shift locked when
 * the stream ends, with a drag held.
 */
function keys() {
  const s = script();
  s.helper(begin(0, 1, 1));
  const row = keyRow(s);
  const [CTRL, ALT, SHIFT, WIN] = MOD_KEYS;
  // Ctrl armed on the key row, then z from the box: one chord in one step.
  row.tap(SETTLE_MS, CTRL);
  row.typed(700, text(0, 'z'));
  // Shift locked goes down at once; letters then go as character keys. Esc with Ctrl armed, as the
  // Task Manager chip will send it, leaves the locked Shift out of its chord.
  row.tap(900, SHIFT);
  row.tap(1000, SHIFT);
  for (const [i, c] of [...'the'].entries()) row.typed(1200 + i * 110, text(0, c));
  row.tap(1600, CTRL);
  row.key(1700, 'Escape');
  row.typed(1900, text(0, 'b'));
  row.tap(2100, SHIFT);
  // Alt locked, then Tab, Tab, then Alt unlocked: the window switcher.
  row.tap(2300, ALT);
  row.tap(2400, ALT);
  row.key(2600, 'Tab');
  row.key(2800, 'Tab');
  row.tap(3000, ALT);
  // A swiped word with Ctrl armed: its first letter makes the chord. Then a Backspace with Ctrl armed.
  row.tap(3200, CTRL);
  row.typed(3400, text(0, 'hello '));
  row.tap(3600, CTRL);
  row.typed(3800, text(1, ''));
  // Win with l would lock the PC: the helper refuses it.
  row.tap(4000, WIN);
  row.typed(4200, text(0, 'l'));
  // Ctrl locked: a letter as a character key, and an emoji as text, which the helper refuses.
  row.tap(4400, CTRL);
  row.tap(4500, CTRL);
  row.typed(4700, text(0, 'x'));
  row.typed(4900, text(0, '\u{1F600}'));
  row.tap(5100, CTRL);
  // A paste of 300 characters with line breaks, once the owner says yes: it goes at the text's
  // pace. A Compose line and its Enter, then a chord, come while it waits, and go behind it.
  s.add(5300, text(0, paste()));
  row.typed(5360, text(0, 'the quick brown fox'), key('Enter', 'tap', 1));
  row.tap(5380, CTRL);
  row.typed(5400, text(0, 's'));
  // Shift locked and the key row's arrow held: a tap, then the repeat.
  row.tap(6100, SHIFT);
  row.tap(6200, SHIFT);
  row.key(6400, 'ArrowRight');
  for (let t = KEY_REPEAT_AFTER_MS; t <= 1000; t += KEY_REPEAT_EVERY_MS) row.key(6400 + t, 'ArrowRight');
  // A paste with Shift locked goes as text, as the helper's own keys recording sends it, and rel
  // while it waits: the rest is dropped, and the PC let go of Shift. Twice.
  s.add(7600, text(0, paste()));
  s.add(7650, { type: 'rel' });
  s.add(7670, { type: 'rel' });
  row.letGo();
  // Shift locked when the stream ends, with a drag held.
  row.tap(8000, SHIFT);
  row.tap(8100, SHIFT);
  const at = drag(s, 8300, [300, 300], [800, 600], 300, false);
  return {
    name: 'keys',
    about: 'the key row through the page\'s own rules: chords, locked modifiers, a paste with line breaks and keys behind it, rel',
    steps: s.sorted(),
    end: at + 100,
  };
}

/** A pause longer than this in the trace is cut to it: the paces work at shorter times. */
const LONGEST_PAUSE_MS = 1000;

/**
 * The live steps of proof 2's keyboard trace, laid end to end: each event of the hidden box handed
 * to the page's own typedStep, and what it gives (changes, and the keys it sends on its own), at
 * the event's time.
 */
function keyboardA() {
  const s = script();
  s.helper(begin(0, 1, 1));
  let at = SETTLE_MS;
  for (const step of readTrace(TRACE_TEXT).steps.filter((x) => x.mode === 'live')) {
    let state = TYPED_START;
    let last = null;
    for (const { e, ev } of liveEvents(step)) {
      const r = typedStep(state, ev);
      state = r.state;
      if (r.out.length === 0) continue;
      const time = Math.round(e.at);
      at += last === null ? LONGEST_PAUSE_MS : Math.min(time - last, LONGEST_PAUSE_MS);
      last = time;
      s.add(at, ...r.out);
    }
  }
  at = drag(s, at + 300, [960, 540], [1200, 700], 300, false);
  return { name: 'keyboard-A', about: 'the live text of proof 2\'s keyboard trace through typedStep, long pauses cut to 1 s', steps: s.sorted(), end: at + 100 };
}

export const RECORDINGS = Object.freeze([pattern(), gestures(), phrases(), changes(), keys(), keyboardA()]);
